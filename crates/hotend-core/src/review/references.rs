//! Original design references come only from the core's record of a send,
//! never the conversation supplied by an agent, a preview or an upload path.
use crate::attachments::{self, Detail};
use crate::paths::DataDir;
use crate::settings::Settings;

use super::MakerGoal;

pub(crate) const NAMES: [&str; 2] = ["Maker reference A", "Maker reference B"];
const WORKER_IMAGES: usize = 8;

pub(crate) struct Budget {
    count: usize,
    encoded: usize,
}

impl Budget {
    /// Never displace a rendered view. Reserve space for the text, labels,
    /// provider envelope and prologue before adding base64 pictures.
    pub fn remaining(limit: usize, views: &[(String, Vec<u8>)]) -> Self {
        let remaining = limit.saturating_sub(crate::chat_pictures::REQUEST_MARGIN);
        Self {
            count: WORKER_IMAGES.saturating_sub(views.len()).min(NAMES.len()),
            encoded: views.iter().fold(remaining, |room, (_, bytes)| {
                room.saturating_sub(bytes.len().div_ceil(3) * 4)
            }),
        }
    }

    /// Recheck just the prefix that fit the original request, without
    /// rendering new views to estimate how many bytes were free.
    pub fn stored(views: &[String]) -> Self {
        Self {
            count: NAMES
                .iter()
                .filter(|name| views.iter().any(|v| v == **name))
                .count(),
            encoded: usize::MAX,
        }
    }
}

#[derive(Default)]
pub(crate) struct References {
    pub images: Vec<(String, Vec<u8>)>,
    pub digests: Vec<String>,
}

impl References {
    /// Only the combined hash is stored. Names, file hashes, paths, image
    /// bytes and run identifiers stay out of the review audit and text.
    pub fn hash(&self, base: String) -> String {
        if self.digests.is_empty() {
            return base;
        }
        let key = serde_json::json!([base, self.digests]);
        crate::util::sha256_hex(key.to_string().as_bytes())
    }
}

pub(crate) fn load(
    data: &DataDir,
    project: &str,
    chat: &str,
    settings: &Settings,
    goal: &mut MakerGoal<'_>,
    mut budget: Budget,
) -> References {
    let mut refs = References::default();
    if budget.count == 0 || goal.runs.is_empty() || !settings.review.on() {
        return refs;
    }
    let Some(provider) = super::reviewer(settings).map(|p| p.kind) else {
        return refs;
    };
    if settings.provider.as_ref().map(|p| p.kind) != Some(provider) {
        return refs;
    }
    let Some(since) = settings.pictures.review_since(provider) else {
        return refs;
    };
    let Ok(entries) = attachments::entries(data, project, chat) else {
        return refs;
    };

    // The original drawing and the latest correction have priority. A
    // picture sent more than once appears only once, in its normal form.
    let mut eligible: Vec<_> = entries
        .iter()
        .filter_map(|entry| {
            let line = entry
                .sent
                .iter()
                .filter(|sent| {
                    sent.review_provider == Some(provider)
                        && (since..goal.built_at_ms).contains(&sent.at_ms)
                        && sent.form_sha256 == entry.form_sha256(sent.detail)
                })
                .filter_map(|sent| goal.runs.get(sent.run_id.as_str()))
                .min()?;
            Some((*line, entry))
        })
        .collect();
    eligible.sort_by_key(|(line, _)| *line);
    if let [_, rest @ ..] = eligible.as_mut_slice() {
        rest.sort_by_key(|(line, _)| std::cmp::Reverse(*line));
    }
    for (line, entry) in eligible.into_iter().take(NAMES.len()) {
        if refs.images.len() == budget.count {
            break;
        }
        if entry.width.max(entry.height) > attachments::SIDES.side
            || entry.width.min(entry.height) == 0
            || refs.digests.contains(&entry.sha256)
        {
            continue;
        }
        let Ok(Some(bytes)) = attachments::read_form(data, project, chat, entry, Detail::Normal)
        else {
            continue;
        };
        if bytes.len() as u64 > crate::redraw::MAX_NORMAL_BYTES {
            continue;
        }
        let Some(left) = budget.encoded.checked_sub(bytes.len().div_ceil(3) * 4) else {
            break;
        };
        budget.encoded = left;
        let name = NAMES[refs.images.len()];
        goal.lines[line].push_str(&format!(" [{name}]"));
        refs.images.push((name.to_owned(), bytes));
        refs.digests.push(entry.sha256.clone());
    }
    refs
}
