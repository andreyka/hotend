//! The pictures of one message: what the core puts into the run, decided from its own record
//! of what it sent ([`crate::attachments`]), never from what the agent handed back.
//!
//! The core alone puts picture bytes into a run, in two parameters of `agent.run`
//! (docs/PROTOCOL.md section 5):
//! - `user_message.attachments`: the pictures the person chose for this message, each its
//!   sent form as base64 with the marker that stands for it in the stored conversation;
//! - `carry`: for markers of earlier messages, the picture again or a plain line.
//!
//! A marker in the stored conversation only places a picture there. Before anything is
//! carried, each marker is checked against the core's record for this chat: one that names a
//! picture the core did not send in this chat is left as the plain line it is and never
//! carried. Pictures are carried newest first, at most [`MAX_CARRIED`], within a byte budget
//! under the egress cap on one request, and only to a model that takes pictures and a
//! provider the person agreed to; the rest go as plain lines.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};

use crate::attachments::{self, AttachmentEntry, Detail};
use crate::core::CoreError;
use crate::egress::PictureGrant;
use crate::paths::DataDir;
use crate::vision::Sight;

/// The most earlier pictures sent again with one message.
pub const MAX_CARRIED: usize = 12;
/// What one request keeps free for everything but pictures, past the stored conversation's
/// own size: the instructions, the tool definitions, the new text and the answer's turns.
pub const REQUEST_MARGIN: usize = 1024 * 1024;

/// A picture the person chose for this message, and its form.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chosen {
    pub sha256: String,
    pub detail: Detail,
}

/// What a message's pictures put into its run.
#[derive(Clone, Default)]
pub struct Plan {
    /// `user_message.attachments` of `agent.run`.
    pub attachments: Vec<Value>,
    /// `carry` of `agent.run`.
    pub carry: Vec<Value>,
    /// What the egress lets the run send.
    pub grant: PictureGrant,
    /// The core's record of this message: written before the run can make a request.
    pub sends: Vec<(String, Detail)>,
    /// The marker of every form put into this run, by the form's SHA-256: what a returned
    /// conversation may hold in its place.
    pub markers: BTreeMap<String, String>,
    /// For the audit: each picture sent, and how many were carried or went as lines.
    pub audit: Value,
    /// Sentences for the person about how the pictures went: a fine form sent in the normal
    /// form, for a model not documented to take it.
    pub notes: Vec<String>,
}

impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plan")
            .field("attachments", &self.attachments.len())
            .field("carry", &self.carry.len())
            .field("sends", &self.sends)
            .finish_non_exhaustive()
    }
}

/// The text a picture's name takes in a marker or a line: `the picture "<name>"`, or `a
/// picture` without a name. The name is the picked file's, untrusted: it is cleaned as the
/// quoted use line of a chat's opening note is, so that neither a quote nor a square
/// bracket in it can close the marker or the line.
fn named(entry: &AttachmentEntry) -> String {
    let name = crate::research::plain(
        &crate::core::note_safe(&entry.name),
        attachments::NAME_CHARS,
    );
    if name.is_empty() {
        "a picture".to_owned()
    } else {
        format!("the picture \"{name}\"")
    }
}

fn detail_word(detail: Detail) -> &'static str {
    match detail {
        Detail::Normal => "normal",
        Detail::Fine => "fine",
    }
}

/// The marker that stands for a picture sent with a message.
pub fn marker(entry: &AttachmentEntry, detail: Detail) -> String {
    format!(
        "[Hotend attachment {} {}: {} was attached here]",
        entry.sha256,
        detail_word(detail),
        named(entry)
    )
}

/// The plain line a marker becomes when its picture is not sent again.
fn line(entry: &AttachmentEntry, detail: Detail, reason: &str) -> String {
    let form = entry.form_sha256(detail);
    format!(
        "[{} ({}) was attached here earlier; {reason}]",
        named(entry),
        &form[..8.min(form.len())]
    )
}

/// The attachment and form a marker names, if `text` is one in Hotend's form.
fn parse_marker(text: &str) -> Option<(String, Detail)> {
    let rest = text.strip_prefix("[Hotend attachment ")?;
    if !text.ends_with(" was attached here]") {
        return None;
    }
    let (sha256, rest) = rest.split_once(' ')?;
    let (word, _) = rest.split_once(':')?;
    let detail = match word {
        "normal" => Detail::Normal,
        "fine" => Detail::Fine,
        _ => return None,
    };
    attachments::is_sha256(sha256).then(|| (sha256.to_owned(), detail))
}

/// The markers of a stored conversation, newest first, each once: the items after the first
/// of a maker's message with a list for its content (the first is the maker's own text,
/// never read as a marker).
pub fn markers_in(history: &[Value]) -> Vec<(String, String, Detail)> {
    let mut found = Vec::new();
    for message in history {
        if message["kind"] != "request" {
            continue;
        }
        let Some(parts) = message["parts"].as_array() else {
            continue;
        };
        for part in parts {
            if part["part_kind"] != "user-prompt" {
                continue;
            }
            let Some(items) = part["content"].as_array() else {
                continue;
            };
            for item in items.iter().skip(1) {
                if let Some(text) = item.as_str()
                    && let Some((sha256, detail)) = parse_marker(text)
                {
                    found.push((text.to_owned(), sha256, detail));
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    found.reverse();
    found.retain(|(text, _, _)| seen.insert(text.clone()));
    found
}

/// Whether the core's record says it sent this form of this picture in this chat.
fn recorded(entries: &[AttachmentEntry], sha256: &str, detail: Detail) -> Option<AttachmentEntry> {
    entries
        .iter()
        .find(|e| e.sha256 == sha256 && e.sent.iter().any(|s| s.detail == detail))
        .cloned()
}

/// Everything about a message's pictures, before anything is sent.
pub struct Ask<'a> {
    pub data: &'a DataDir,
    pub project_id: &'a str,
    pub chat_id: &'a str,
    pub history: &'a [Value],
    pub chosen: &'a [Chosen],
    pub sight: &'a Sight,
    /// Whether the person agreed that pictures go to this provider.
    pub consented: bool,
    pub provider_name: &'static str,
    /// The egress cap on one request, in bytes.
    pub max_request_bytes: usize,
}

fn refuse(message: String) -> CoreError {
    CoreError::InvalidInput(message)
}

/// The plan for one message. Refused, with a sentence for the person and nothing sent, when a
/// chosen picture cannot go: no agreement for this provider, a model that takes no pictures,
/// a picture that no longer waits or is no longer as it was kept, or more bytes than one
/// request may carry. The fine form chosen for a model not documented to take it goes in
/// the normal form, with a note that says so ([`Plan::notes`]).
pub fn plan(ask: &Ask<'_>) -> Result<Plan, CoreError> {
    let entries = attachments::entries(ask.data, ask.project_id, ask.chat_id)?;
    let fine_ok = matches!(ask.sight, Sight::Pictures { fine: true });
    let history_bytes = serde_json::to_string(ask.history).map_or(0, |text| text.len());
    let mut budget = ask
        .max_request_bytes
        .saturating_sub(history_bytes)
        .saturating_sub(REQUEST_MARGIN);
    let mut plan = Plan::default();
    let mut sent = Vec::new();

    if !ask.chosen.is_empty() {
        if !ask.consented {
            return Err(refuse(format!(
                "Pictures go to {} only after you agree in Hotend's dialog that names it: \
                 nothing was sent.",
                ask.provider_name
            )));
        }
        if let Sight::Blind(reason) = ask.sight {
            return Err(refuse(reason.clone()));
        }
        if ask.chosen.len() > attachments::MAX_PENDING {
            return Err(refuse(
                "A message takes at most four pictures: nothing was sent.".to_owned(),
            ));
        }
        let mut chosen_shas = BTreeSet::new();
        for choice in ask.chosen {
            if !chosen_shas.insert(choice.sha256.as_str()) {
                return Err(refuse(
                    "The same picture is chosen twice: nothing was sent.".to_owned(),
                ));
            }
            let Some(entry) = entries
                .iter()
                .find(|e| e.sha256 == choice.sha256 && e.waiting)
            else {
                return Err(refuse(
                    "A chosen picture no longer waits to be sent with this chat: add it again. \
                     Nothing was sent."
                        .to_owned(),
                ));
            };
            // The fine form goes only to a model documented to take it: for another one the
            // normal form goes, and the person is told so. The message is not refused for it.
            let detail = if choice.detail == Detail::Fine && !fine_ok {
                plan.notes.push(format!(
                    "{} went in normal detail: this model is not documented to take fine \
                     detail.",
                    capitalised(&named(entry))
                ));
                Detail::Normal
            } else {
                choice.detail
            };
            let Some(bytes) =
                attachments::read_form(ask.data, ask.project_id, ask.chat_id, entry, detail)?
            else {
                return Err(refuse(format!(
                    "{} is no longer as Hotend kept it: remove it and add it again. Nothing \
                     was sent.",
                    capitalised(&named(entry))
                )));
            };
            let b64 = BASE64.encode(&bytes);
            if b64.len() > budget {
                return Err(refuse(
                    "These pictures are too large to send together with this conversation: \
                     send fewer, choose normal detail, or start a new chat. Nothing was sent."
                        .to_owned(),
                ));
            }
            budget -= b64.len();
            let form = entry.form_sha256(detail).to_owned();
            let text = marker(entry, detail);
            plan.attachments.push(json!({
                "sha256": form, "marker": text, "jpeg_b64": b64,
            }));
            plan.markers.insert(form.clone(), text);
            plan.grant.granted.insert(form.clone());
            plan.sends.push((entry.sha256.clone(), detail));
            sent.push(json!({
                "sha256": entry.sha256, "detail": detail_word(detail),
                "form_sha256": form, "bytes": bytes.len(),
            }));
        }
    }

    let (mut carried, mut lines) = (0usize, 0usize);
    for (text, sha256, detail) in markers_in(ask.history) {
        // A marker the core's record does not back stays the plain line it is.
        let Some(entry) = recorded(&entries, &sha256, detail) else {
            continue;
        };
        let reason = if !ask.consented {
            Some(format!(
                "it is not sent to {} while pictures are off",
                ask.provider_name
            ))
        } else if matches!(ask.sight, Sight::Blind(_)) {
            Some("it is not sent to this model, which takes no pictures".to_owned())
        } else if carried >= MAX_CARRIED {
            Some("it is not shown again".to_owned())
        } else {
            None
        };
        if let Some(reason) = reason {
            plan.carry
                .push(json!({"marker": text, "line": line(&entry, detail, &reason)}));
            lines += 1;
            continue;
        }
        // The fine form goes only to a model documented to take it; the normal form of the
        // same picture stands in for it.
        let form_detail = if detail == Detail::Fine && !fine_ok {
            Detail::Normal
        } else {
            detail
        };
        // A form already in this run (attached again now, or a later mention) goes once.
        if plan.markers.contains_key(entry.form_sha256(form_detail)) {
            plan.carry.push(json!({"marker": text,
                "line": line(&entry, detail, "it is shown again where it was attached later")}));
            lines += 1;
            continue;
        }
        let Some(bytes) =
            attachments::read_form(ask.data, ask.project_id, ask.chat_id, &entry, form_detail)?
        else {
            plan.carry.push(json!({"marker": text,
                "line": line(&entry, detail, "it is no longer on this PC")}));
            lines += 1;
            continue;
        };
        let b64 = BASE64.encode(&bytes);
        if b64.len() > budget {
            plan.carry.push(json!({"marker": text,
                "line": line(&entry, detail, "it is not shown again")}));
            lines += 1;
            continue;
        }
        budget -= b64.len();
        let form = entry.form_sha256(form_detail).to_owned();
        plan.markers.insert(form.clone(), text.clone());
        plan.grant.granted.insert(form.clone());
        plan.carry
            .push(json!({"marker": text, "sha256": form, "jpeg_b64": b64}));
        carried += 1;
    }
    plan.grant.known = attachments::project_known(ask.data, ask.project_id)?;
    plan.audit = json!({"sent": sent, "carried": carried, "lines": lines});
    Ok(plan)
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "chat_pictures_tests.rs"]
mod tests;

/// The title and text of Hotend's own dialog in which the person agrees that what they
/// attach goes to `provider` (`attachment_consent`). It names the provider in both, and it
/// holds for every kind of attachment that goes this way: pictures, and pages of PDF files
/// with their text. For Ollama it says that they stay on this computer.
pub fn consent_text(provider: crate::egress::ProviderKind) -> (String, String) {
    let name = crate::review::provider_name(provider);
    let local = provider == crate::egress::ProviderKind::Ollama;
    let title = if local {
        "Show your pictures to the model Ollama runs on this computer?".to_owned()
    } else {
        format!("Send your pictures to {name}?")
    };
    let receiver = if local {
        "the model that Ollama runs on this computer".to_owned()
    } else {
        format!("{name}, the AI provider you chose")
    };
    let mut lines = vec![
        format!(
            "Pictures you attach to a message, and pages of PDF files you attach with their \
             text, first go to {receiver} when you send that message."
        ),
        "What goes is what Hotend drew again: each picture or page as a JPEG of its pixels \
         alone, and a page's text as plain lines. The file's name goes as a cleaned line; \
         nothing else of the file goes."
            .to_owned(),
        format!(
            "Pictures and pages of earlier messages of the same chat go again with later \
             messages, at most {MAX_CARRIED}, so that the model still sees them."
        ),
        format!(
            "When design reviews are on, each review, including automatic reviews, can show \
             up to two pictures you send in that chat to the reviewer at {name}. A reviewer \
             at another provider gets no pictures from the chat."
        ),
    ];
    if local {
        lines.push(
            "They stay on this computer: Hotend sends them only to Ollama, on this computer."
                .to_owned(),
        );
    } else {
        lines.push(format!(
            "{name} handles them under its own terms, as it does your messages."
        ));
    }
    lines.push(
        "You can withdraw this in the settings at any time. Then nothing you attach goes, and \
         earlier attachments are named in plain lines only."
            .to_owned(),
    );
    (title, lines.join("\n\n"))
}
