//! The print verdict in words, from the one `[verdict]` table of `sentences.toml`:
//! - the assistant's block ([`block`], [`lines`]): codes, slicer keys and rule ids kept, with the
//!   plan's own sentence for a block and Hotend's words for a refused setting;
//! - the rows people read in the window and on the command line ([`rows`]): no code, no slicer
//!   key, no rule id; each with its kind (`fact`, `note`, `problem`, `question`).
//!
//! Numbers, part names, plate words, block sentences and setting words are filled in when a
//! line is made. The order is what the plan decides, then what blocks it or what a slice
//! refuses, then what the maker can change; the part lines come last and only explain.

use hotend_settings::RuleBook;
use hotend_settings::explain::{Catalogue, VerdictPlace as V};
use serde::{Deserialize, Serialize};

use super::printability::{
    Judged, PartBlocked, Printability, SlicerCheck, Supports, VerdictStatus,
};

/// The most bytes the assistant's verdict block holds, its heading included.
pub const MAX_BLOCK_BYTES: usize = 1024;

/// The heading of the assistant's verdict block.
pub const BLOCK_HEADING: &str = "print verdict:";

/// How a row reads: a plain statement of the plan or of a slice's own figures, a remark worth
/// a look, something that stops a print, or something not known yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    Fact,
    Note,
    Problem,
    Question,
}

/// One row people read: a stable key, its kind and its sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerdictRow {
    pub key: String,
    pub kind: RowKind,
    pub text: String,
}

/// The assistant's lines of a verdict: the plate first, then the slicer check and the plate
/// that works, then one line per part (and its longest bridge). `None` when the catalogue
/// cannot be read (a fault of Hotend's data, which the data tests catch).
pub fn lines(verdict: &Printability) -> Option<Vec<String>> {
    let (plate_lines, part_lines) = assistant_lines(verdict)?;
    Some(
        plate_lines
            .into_iter()
            .chain(part_lines.into_iter().flatten())
            .collect(),
    )
}

/// The assistant's block: [`BLOCK_HEADING`] and the lines, cut at a whole part so that it
/// holds at most [`MAX_BLOCK_BYTES`] bytes in every case; the parts that do not fit are counted
/// in a last line.
pub fn block(verdict: &Printability) -> Option<String> {
    let (plate_lines, part_lines) = assistant_lines(verdict)?;
    fit(BLOCK_HEADING, plate_lines, part_lines, "more_parts")
}

/// A block for the assistant: `heading`, the `head` lines, then whole `groups` while they
/// fit, the groups left out counted in a last line (the `[verdict]` sentence `more`, with its
/// `count`). It holds at most [`MAX_BLOCK_BYTES`] bytes in every case: whole lines are
/// dropped from the end until it fits, and as the last resort the first line is cut at a
/// character boundary. `None` when the catalogue cannot be read.
pub(super) fn fit(
    heading: &str,
    head: Vec<String>,
    groups: Vec<Vec<String>>,
    more: &str,
) -> Option<String> {
    let catalogue = RuleBook::builtin().ok()?.catalogue().clone();
    let size = |lines: &[String]| {
        heading.len() + 1 + lines.iter().map(|line| line.len() + 1).sum::<usize>()
    };
    // Room for the count line, in case a later group does not fit.
    let reserve = catalogue
        .verdict(more, &[("count", V::Whole(9999))])
        .map_or(0, |text| text.len() + 1);
    let mut kept: Vec<String> = head;
    let total = groups.len();
    let mut dropped = 0usize;
    for (index, group) in groups.into_iter().enumerate() {
        let mut with = kept.clone();
        with.extend(group);
        let tail = if index + 1 < total { reserve } else { 0 };
        if dropped == 0 && size(&with) + tail <= MAX_BLOCK_BYTES {
            kept = with;
        } else {
            dropped += 1;
        }
    }
    if dropped > 0 {
        let count = i64::try_from(dropped).unwrap_or(i64::MAX);
        kept.push(
            catalogue
                .verdict(more, &[("count", V::Whole(count))])
                .ok()?,
        );
    }
    // The first lines carry the plan's own block sentence: a whole line is dropped from the
    // end until the block fits; as the last resort the first line itself is cut, at a
    // character boundary, so that the block holds at most MAX_BLOCK_BYTES bytes whatever the
    // sentence.
    while size(&kept) > MAX_BLOCK_BYTES && kept.len() > 1 {
        kept.pop();
    }
    if size(&kept) > MAX_BLOCK_BYTES
        && let Some(line) = kept.first_mut()
    {
        const CUT: &str = "…";
        let room = MAX_BLOCK_BYTES.saturating_sub(heading.len() + 2 + CUT.len());
        let mut end = room.min(line.len());
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        line.truncate(end);
        line.push_str(CUT);
    }
    let mut out = String::from(heading);
    out.push('\n');
    for line in kept {
        out.push_str(&line);
        out.push('\n');
    }
    Some(out)
}

/// The rows people read. `None` when the catalogue cannot be read.
pub fn rows(verdict: &Printability) -> Option<Vec<VerdictRow>> {
    let book = RuleBook::builtin().ok()?;
    let catalogue = book.catalogue();
    let say = |id: &str, places: &[(&'static str, V<'_>)]| catalogue.verdict(id, places).ok();
    let row = |key: &str, kind: RowKind, text: String| VerdictRow {
        key: key.to_owned(),
        kind,
        text,
    };
    let plate = plate_word(catalogue, verdict.plate_type.as_deref());
    let works = verdict
        .works_on
        .as_deref()
        .map(|token| plate_word(catalogue, Some(token)));
    let mut out = Vec::new();
    match verdict.status {
        VerdictStatus::NotJudged => {
            return Some(vec![row(
                "plate",
                RowKind::Question,
                say("not_judged", &[])?,
            )]);
        }
        VerdictStatus::Planned => {
            let judged = verdict.plate.as_ref()?;
            // The plan of the chosen plate is a plain fact; the plan of a plate taken because
            // none is chosen is worth a look.
            let (id, kind) = if verdict.assumed {
                ("row.planned_assumed", RowKind::Note)
            } else {
                ("row.planned", RowKind::Fact)
            };
            let text = decided(catalogue, id, &[("plate", V::Text(&plate))], judged, false)?;
            out.push(row("plate", kind, text));
        }
        VerdictStatus::Blocked => {
            let blocked = verdict.blocked.as_ref()?;
            let reason = V::Text(&blocked.sentence);
            let text = match (&blocked.part, verdict.assumed) {
                (_, true) => say("row.blocked_assumed", &[("reason", reason)])?,
                (Some(part), false) => say(
                    "row.blocked_part",
                    &[
                        ("plate", V::Text(&plate)),
                        ("part", V::Text(part)),
                        ("reason", reason),
                    ],
                )?,
                (None, false) => say(
                    "row.blocked",
                    &[("plate", V::Text(&plate)), ("reason", reason)],
                )?,
            };
            out.push(row("plate", RowKind::Problem, text));
            if !verdict.assumed {
                out.push(match &works {
                    Some(other) => row(
                        "works",
                        RowKind::Note,
                        say("works_on", &[("plate", V::Text(other))])?,
                    ),
                    None => row("works", RowKind::Problem, say("works_nowhere", &[])?),
                });
            }
        }
    }
    match &verdict.slicer_check {
        SlicerCheck::Checked { refused } if refused.is_empty() => {
            out.push(row("slicer", RowKind::Fact, say("checked", &[])?));
        }
        SlicerCheck::Checked { refused } => {
            for (index, refusal) in refused.iter().enumerate() {
                let setting = V::Text(&refusal.setting);
                let text = if refusal.is_unmeasured() {
                    say(
                        "row.refused_unmeasured",
                        &[("setting", setting), ("plate", V::Text(&plate))],
                    )?
                } else {
                    say("row.refused_profile", &[("setting", setting)])?
                };
                out.push(row(&format!("refused:{index}"), RowKind::Problem, text));
            }
            out.push(match &works {
                Some(other) => row(
                    "refused_works",
                    RowKind::Note,
                    say("refused_works_on", &[("plate", V::Text(other))])?,
                ),
                None => row(
                    "refused_works",
                    RowKind::Problem,
                    say("refused_nowhere", &[])?,
                ),
            });
        }
        SlicerCheck::NotChecked if verdict.status == VerdictStatus::Planned => {
            out.push(row("slicer", RowKind::Question, say("not_checked", &[])?));
        }
        SlicerCheck::NotChecked => {}
    }
    for line in &verdict.parts {
        let key = format!("part:{}", line.part);
        match (&line.judged, &line.blocked) {
            (Some(judged), _) => {
                let text = decided(
                    catalogue,
                    "row.part",
                    &[("part", V::Text(&line.part))],
                    judged,
                    false,
                )?;
                out.push(row(&key, RowKind::Fact, text));
                if let Some(span) = judged.bridges_mm {
                    out.push(row(
                        &format!("bridge:{}", line.part),
                        RowKind::Fact,
                        say(
                            "part_bridge",
                            &[("part", V::Text(&line.part)), ("span", V::Number(span))],
                        )?,
                    ));
                }
            }
            (None, Some(blocked)) if says_more(verdict, blocked) => out.push(row(
                &key,
                RowKind::Problem,
                say(
                    "row.part_blocked",
                    &[
                        ("part", V::Text(&line.part)),
                        ("reason", V::Text(&blocked.sentence)),
                    ],
                )?,
            )),
            (None, _) => {}
        }
    }
    Some(out)
}

/// Whether a part's own block says more than the plate's: its sentence differs from the
/// plate's block sentence (the same sentence is said once, on the plate's line).
fn says_more(verdict: &Printability, blocked: &PartBlocked) -> bool {
    verdict
        .blocked
        .as_ref()
        .is_none_or(|plate| plate.sentence != blocked.sentence)
}

/// One `question` row per guess a requirement of the model or a device's data rests on
/// ([`crate::guesses`]): for a guessed size "<label> <value> <unit> is
/// Hotend's guess. Measure the real thing it stands for.", then " Note: <note>." when the
/// requirement has one; for a question with no size behind it, the question's text. At most
/// [`crate::guesses::GUESS_LINES`], picked as every shown list of guesses is
/// ([`crate::guesses::shown`]: turns between the questions with no size behind them and the
/// guessed sizes, in the order picked), then one row that counts the rest. Guessed sizes no
/// requirement lists have no row here (the proof and the Print review name them). `None`
/// when the catalogue cannot be read.
pub fn guess_rows(guesses: &[crate::guesses::Guess]) -> Option<Vec<VerdictRow>> {
    let book = RuleBook::builtin().ok()?;
    let catalogue = book.catalogue();
    let resting: Vec<crate::guesses::Guess> = guesses
        .iter()
        .filter(|guess| guess.requirement.is_some())
        .cloned()
        .collect();
    let (shown, more) = crate::guesses::shown(&resting);
    let mut out = Vec::new();
    for (index, guess) in shown.iter().enumerate() {
        let note = guess.note.as_deref().filter(|note| !note.is_empty());
        let text = match (guess.words(), note) {
            (Some(words), Some(note)) => catalogue.verdict(
                "row.guess_note",
                &[("guess", V::Text(&words)), ("note", V::Text(note))],
            ),
            (Some(words), None) => catalogue.verdict("row.guess", &[("guess", V::Text(&words))]),
            (None, _) => {
                catalogue.verdict("row.guess_asked", &[("question", V::Text(&guess.label))])
            }
        };
        out.push(VerdictRow {
            key: format!("guess:{index}"),
            kind: RowKind::Question,
            text: text.ok()?,
        });
    }
    if more > 0 {
        out.push(VerdictRow {
            key: "guess:more".to_owned(),
            kind: RowKind::Question,
            text: catalogue
                .verdict(
                    "row.guess_more",
                    &[("count", V::Whole(i64::try_from(more).unwrap_or(i64::MAX)))],
                )
                .ok()?,
        });
    }
    Some(out)
}

/// `rows` (a verdict's or a summary's) with the rows of the guesses a requirement rests on
/// ([`guess_rows`]): after the rows that open with a problem, before everything else, so a
/// verdict or a summary never opens with a plain fact while a guess is open. Rows that are
/// empty stay empty (nothing is shown without a verdict or a summary).
pub fn with_guesses(rows: Vec<VerdictRow>, guesses: &[crate::guesses::Guess]) -> Vec<VerdictRow> {
    if rows.is_empty() {
        return rows;
    }
    let asked = guess_rows(guesses).unwrap_or_default();
    let at = rows
        .iter()
        .take_while(|row| row.kind == RowKind::Problem)
        .count();
    let mut out = rows;
    out.splice(at..at, asked);
    out
}

/// The one row of a stored verdict made for other settings than the current ones.
pub fn other_settings_rows() -> Option<Vec<VerdictRow>> {
    let book = RuleBook::builtin().ok()?;
    Some(vec![VerdictRow {
        key: "other_settings".to_owned(),
        kind: RowKind::Question,
        text: book.catalogue().verdict("row.other_settings", &[]).ok()?,
    }])
}

fn plate_word(catalogue: &Catalogue, token: Option<&str>) -> String {
    token
        .map(|token| catalogue.plate_word(token).unwrap_or(token).to_owned())
        .unwrap_or_default()
}

/// The plate's lines, and the lines of each part (its line and its longest bridge), for the
/// assistant.
fn assistant_lines(verdict: &Printability) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    let book = RuleBook::builtin().ok()?;
    let catalogue = book.catalogue();
    let say = |id: &str, places: &[(&'static str, V<'_>)]| catalogue.verdict(id, places).ok();
    let plate = plate_word(catalogue, verdict.plate_type.as_deref());
    let mut lines = Vec::new();
    match verdict.status {
        VerdictStatus::NotJudged => {
            lines.push(say("not_judged", &[])?);
            return Some((lines, Vec::new()));
        }
        VerdictStatus::Planned => {
            let judged = verdict.plate.as_ref()?;
            let id = if verdict.assumed {
                "planned_assumed"
            } else {
                "planned"
            };
            lines.push(decided(
                catalogue,
                id,
                &[("plate", V::Text(&plate))],
                judged,
                true,
            )?);
        }
        VerdictStatus::Blocked => {
            let blocked = verdict.blocked.as_ref()?;
            let code = V::Text(&blocked.code);
            let reason = V::Text(&blocked.sentence);
            lines.push(match (&blocked.part, verdict.assumed) {
                (_, true) => say("blocked_assumed", &[("code", code), ("reason", reason)])?,
                (Some(part), false) => say(
                    "blocked_part",
                    &[
                        ("plate", V::Text(&plate)),
                        ("code", code),
                        ("part", V::Text(part)),
                        ("reason", reason),
                    ],
                )?,
                (None, false) => say(
                    "blocked",
                    &[
                        ("plate", V::Text(&plate)),
                        ("code", code),
                        ("reason", reason),
                    ],
                )?,
            });
        }
    }
    let works = verdict
        .works_on
        .as_deref()
        .map(|token| plate_word(catalogue, Some(token)));
    match &verdict.slicer_check {
        SlicerCheck::Checked { refused } if refused.is_empty() => lines.push(say("checked", &[])?),
        SlicerCheck::Checked { refused } => {
            for refusal in refused {
                lines.push(say(
                    "refused",
                    &[
                        ("key", V::Text(&refusal.key)),
                        ("code", V::Text(&refusal.code)),
                        ("setting", V::Text(&refusal.setting)),
                    ],
                )?);
            }
            lines.push(match &works {
                Some(other) => say("refused_works_on", &[("plate", V::Text(other))])?,
                None => say("refused_nowhere", &[])?,
            });
        }
        SlicerCheck::NotChecked if verdict.status == VerdictStatus::Planned => {
            lines.push(say("not_checked", &[])?);
        }
        SlicerCheck::NotChecked => {}
    }
    if verdict.status == VerdictStatus::Blocked && !verdict.assumed {
        lines.push(match &works {
            Some(other) => say("works_on", &[("plate", V::Text(other))])?,
            None => say("works_nowhere", &[])?,
        });
    }
    let mut parts = Vec::new();
    for line in &verdict.parts {
        let copies = V::Whole(i64::from(line.copies));
        let mut group = Vec::new();
        match (&line.judged, &line.blocked) {
            (Some(judged), _) => {
                group.push(decided(
                    catalogue,
                    "part",
                    &[("part", V::Text(&line.part)), ("copies", copies)],
                    judged,
                    true,
                )?);
                if let Some(span) = judged.bridges_mm {
                    group.push(say(
                        "part_bridge",
                        &[("part", V::Text(&line.part)), ("span", V::Number(span))],
                    )?);
                }
            }
            (None, Some(blocked)) if says_more(verdict, blocked) => group.push(say(
                "part_blocked",
                &[
                    ("part", V::Text(&line.part)),
                    ("code", V::Text(&blocked.code)),
                    ("reason", V::Text(&blocked.sentence)),
                ],
            )?),
            (None, _) => {}
        }
        if !group.is_empty() {
            parts.push(group);
        }
    }
    Some((lines, parts))
}

/// A line that states what a plan decides: supports, brim and level, and for the assistant
/// the rules behind them.
fn decided(
    catalogue: &Catalogue,
    id: &str,
    head: &[(&'static str, V<'_>)],
    judged: &Judged,
    with_rules: bool,
) -> Option<String> {
    let supports = catalogue
        .verdict(
            match judged.supports {
                Supports::Off => "supports.off",
                Supports::Offered => "supports.offered",
                Supports::Needed => "supports.needed",
            },
            &[],
        )
        .ok()?;
    let brim = match judged.brim.kind.as_str() {
        "outer" | "inner" | "outer_and_inner" if judged.brim.width_mm > 0.0 => catalogue
            .verdict(
                &format!("brim.{}", judged.brim.kind),
                &[("width", V::Number(judged.brim.width_mm))],
            )
            .ok()?,
        _ => catalogue.verdict("brim.none", &[]).ok()?,
    };
    let rules = judged.rules.join(", ");
    let mut places: Vec<(&'static str, V<'_>)> = head.to_vec();
    places.extend([
        ("supports", V::Text(&supports)),
        ("brim", V::Text(&brim)),
        ("level", V::Whole(judged.level)),
    ]);
    if with_rules {
        places.push(("rules", V::Text(&rules)));
    }
    catalogue.verdict(id, &places).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::gateway::SettingRefusal;
    use crate::modeling::printability::{Blocked, Brim, PartBlocked, PartLine};

    fn judged(supports: Supports, level: i64) -> Judged {
        Judged {
            supports,
            bridges_mm: Some(12.5),
            brim: Brim {
                kind: "outer".into(),
                width_mm: 5.0,
            },
            level,
            rules: vec!["SUP-2".into(), "AD-3".into(), "LVL-1".into()],
        }
    }

    const CONFLICT: &str =
        "PLA must not be printed on the Cool Plate. Put the Textured PEI plate on and tell Hotend.";

    fn refusal(code: &str, key: &str, setting: &str) -> SettingRefusal {
        SettingRefusal {
            code: code.into(),
            key: key.into(),
            setting: setting.into(),
        }
    }

    pub(crate) fn verdicts() -> Vec<Printability> {
        let mut planned = Printability::not_judged();
        planned.status = VerdictStatus::Planned;
        planned.plate_type = Some("textured-pei".into());
        planned.plate = Some(judged(Supports::Offered, 1));
        planned.parts = vec![
            PartLine {
                part: "lid".into(),
                copies: 2,
                blocked: None,
                judged: Some(judged(Supports::Off, 0)),
            },
            PartLine {
                part: "base".into(),
                copies: 1,
                blocked: None,
                judged: Some(judged(Supports::Needed, 1)),
            },
        ];
        let mut assumed = planned.clone();
        assumed.assumed = true;
        let mut checked = planned.clone();
        checked.slicer_check = SlicerCheck::Checked {
            refused: Vec::new(),
        };
        let mut refused = planned.clone();
        refused.slicer_check = SlicerCheck::Checked {
            refused: vec![
                refusal(
                    "setting_unmeasured",
                    "outer_wall_speed",
                    "outer wall speed limit of 100 mm/s",
                ),
                refusal(
                    "setting_key_missing",
                    "bridge_speed",
                    "speed limit for wall lines over nothing of 30 mm/s",
                ),
            ],
        };
        let mut refused_works = refused.clone();
        refused_works.works_on = Some("textured-pei".into());
        refused_works.plate_type = Some("cool".into());
        let mut blocked = Printability::not_judged();
        blocked.status = VerdictStatus::Blocked;
        blocked.plate_type = Some("cool".into());
        blocked.blocked = Some(Blocked {
            code: "plate_material_conflict".into(),
            part: None,
            sentence: CONFLICT.into(),
        });
        blocked.works_on = Some("textured-pei".into());
        blocked.parts = vec![PartLine {
            part: "sleeve".into(),
            copies: 1,
            blocked: Some(PartBlocked {
                code: "plate_material_conflict".into(),
                sentence: CONFLICT.into(),
            }),
            judged: None,
        }];
        let mut blocked_part = blocked.clone();
        blocked_part.blocked = Some(Blocked {
            code: "tall_part_unmeasured".into(),
            part: Some("tower".into()),
            sentence: "The tallest piece on this plate is 160 mm tall as laid out.".into(),
        });
        blocked_part.works_on = None;
        let mut blocked_assumed = blocked_part.clone();
        blocked_assumed.assumed = true;
        vec![
            Printability::not_judged(),
            planned,
            assumed,
            checked,
            refused,
            refused_works,
            blocked,
            blocked_part,
            blocked_assumed,
        ]
    }

    /// Words a verdict never says, matched as whole words, in any case.
    const NEVER: [&str; 4] = ["fine", "ok", "okay", "safe"];

    pub(crate) fn says_never(text: &str) -> Option<String> {
        let lower = text.to_lowercase();
        let words: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
            .filter(|word| !word.is_empty())
            .collect();
        if let Some(word) = words.iter().find(|word| NEVER.contains(word)) {
            return Some((*word).to_owned());
        }
        words
            .windows(2)
            .find(|pair| pair[0] == "will" && pair[1].starts_with("print"))
            .map(|pair| pair.join(" "))
    }

    /// A code, a slicer key or a rule id in a row people read, outside the part names given.
    pub(crate) fn machine_token(text: &str, part_names: &[&str]) -> Option<String> {
        let mut rest = text.to_owned();
        for name in part_names {
            rest = rest.replace(name, " ");
        }
        rest.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .find(|word| {
                let snake = word.contains('_')
                    && word
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
                let rule = word.split_once('-').is_some_and(|(head, tail)| {
                    (2..=4).contains(&head.len())
                        && head.chars().all(|c| c.is_ascii_uppercase())
                        && !tail.is_empty()
                        && tail.chars().all(|c| c.is_ascii_digit())
                });
                snake || rule
            })
            .map(str::to_owned)
    }

    #[test]
    fn no_verdict_sentence_types_a_number_or_says_a_part_will_print() {
        let catalogue = RuleBook::builtin().unwrap().catalogue().clone();
        let mut seen = 0;
        for (id, text) in catalogue.verdict_templates() {
            seen += 1;
            assert!(!text.chars().any(|c| c.is_ascii_digit()), "{id}: {text}");
            assert_eq!(says_never(text), None, "{id}: {text}");
        }
        assert_eq!(seen, hotend_settings::explain::VERDICT.len());
        // The check finds what it looks for: whole words only.
        assert_eq!(says_never("This is fine."), Some("fine".into()));
        assert_eq!(says_never("It will print."), Some("will print".into()));
        assert_eq!(says_never("OK, then."), Some("ok".into()));
        assert_eq!(says_never("finely tuned, safely stored, a token"), None);
        assert_eq!(
            machine_token("refuses outer_wall_speed", &[]),
            Some("outer_wall_speed".into())
        );
        assert_eq!(machine_token("(SUP-2, AD-3)", &[]), Some("SUP-2".into()));
        assert_eq!(machine_token("the lid_top alone", &["lid_top"]), None);
        assert_eq!(machine_token("Textured PEI plate, level 1", &[]), None);
    }

    #[test]
    fn every_verdict_renders_and_never_says_a_part_will_print() {
        for verdict in verdicts() {
            let text = lines(&verdict).unwrap().join("\n");
            assert_eq!(says_never(&text), None, "{text}");
            assert!(!text.contains('{') && !text.contains('}'), "{text}");
            for row in rows(&verdict).unwrap() {
                assert_eq!(says_never(&row.text), None, "{row:?}");
                assert!(!row.text.contains('{'), "{row:?}");
            }
        }
        for row in other_settings_rows().unwrap() {
            assert_eq!(says_never(&row.text), None, "{row:?}");
        }
    }

    #[test]
    fn the_rows_people_read_carry_no_code_key_or_rule_id() {
        for verdict in verdicts() {
            let names: Vec<&str> = verdict
                .parts
                .iter()
                .map(|line| line.part.as_str())
                .collect();
            for row in rows(&verdict).unwrap() {
                assert_eq!(machine_token(&row.text, &names), None, "{row:?}");
            }
        }
    }

    #[test]
    fn the_rows_say_the_decision_the_block_and_what_can_be_changed_in_that_order() {
        let all = verdicts();
        let text = |verdict: &Printability| -> Vec<(RowKind, String)> {
            rows(verdict)
                .unwrap()
                .into_iter()
                .map(|row| (row.kind, row.text))
                .collect()
        };
        assert_eq!(
            text(&all[1])[..3],
            [
                (
                    RowKind::Fact,
                    "Planned on the Textured PEI plate: supports off, may be switched on, an \
                     outer brim of 5 mm, adhesion level 1."
                        .to_owned()
                ),
                (
                    RowKind::Question,
                    "Not checked against the slicer's installed settings yet, so a slice may \
                     still refuse a setting."
                        .to_owned()
                ),
                (
                    RowKind::Fact,
                    "lid alone: supports off, an outer brim of 5 mm, adhesion level 0.".to_owned()
                ),
            ]
        );
        // A blocked plate: the plan's own sentence, then the plate that works. The part's own
        // block says the same sentence, so it is not said again.
        assert_eq!(
            text(&all[6]),
            [
                (
                    RowKind::Problem,
                    format!("Not planned on the Cool Plate. {CONFLICT}")
                ),
                (
                    RowKind::Note,
                    "The Textured PEI plate plans it: choose that plate in the settings."
                        .to_owned()
                ),
            ]
        );
        // A block named for one part, and a part whose own block says something else.
        let tall = text(&all[7]);
        assert_eq!(
            tall[0],
            (
                RowKind::Problem,
                "Not planned on the Cool Plate because of tower. The tallest piece on this \
                 plate is 160 mm tall as laid out."
                    .to_owned()
            )
        );
        assert_eq!(
            tall.last().unwrap(),
            &(
                RowKind::Problem,
                format!("sleeve alone is not planned. {CONFLICT}")
            )
        );
        // A refused setting in Hotend's words, why by its code, then the plate that works.
        let refused = text(&all[5]);
        assert_eq!(
            refused[1..4],
            [
                (
                    RowKind::Problem,
                    "A slice refuses the outer wall speed limit of 100 mm/s: it has never been \
                     measured with this slicer on the Cool Plate."
                        .to_owned()
                ),
                (
                    RowKind::Problem,
                    "A slice refuses the speed limit for wall lines over nothing of 30 mm/s: \
                     the installed slicer profile does not take it."
                        .to_owned()
                ),
                (
                    RowKind::Note,
                    "On the Textured PEI plate a slice refuses none: choose that plate to slice \
                     it."
                    .to_owned()
                ),
            ]
        );
        assert_eq!(
            text(&all[0]),
            [(
                RowKind::Question,
                "Not judged: the print facts of the parts could not be worked out.".to_owned()
            )]
        );
    }

    /// The kind of every row of every verdict, by its key: a plain statement of the plan is a
    /// `fact`; the plan of a plate taken because none is chosen, and the plate that works
    /// instead, stay a `note`.
    #[test]
    fn every_row_has_the_kind_of_its_sentence() {
        use RowKind::{Fact, Note, Problem, Question};
        let all = verdicts();
        let kinds = |verdict: &Printability| -> Vec<(String, RowKind)> {
            rows(verdict)
                .unwrap()
                .into_iter()
                .map(|row| (row.key, row.kind))
                .collect()
        };
        let want = |pairs: &[(&str, RowKind)]| -> Vec<(String, RowKind)> {
            pairs
                .iter()
                .map(|(key, kind)| ((*key).to_owned(), *kind))
                .collect()
        };
        // Parts and their longest bridges: facts wherever they are said.
        let parts = [
            ("part:lid", Fact),
            ("bridge:lid", Fact),
            ("part:base", Fact),
            ("bridge:base", Fact),
        ];
        // not_judged
        assert_eq!(kinds(&all[0]), want(&[("plate", Question)]));
        // planned (row.planned), not checked
        let mut planned = vec![("plate", Fact), ("slicer", Question)];
        planned.extend(parts);
        assert_eq!(kinds(&all[1]), want(&planned));
        // planned_assumed
        let mut assumed = vec![("plate", Note), ("slicer", Question)];
        assumed.extend(parts);
        assert_eq!(kinds(&all[2]), want(&assumed));
        // checked
        let mut checked = vec![("plate", Fact), ("slicer", Fact)];
        checked.extend(parts);
        assert_eq!(kinds(&all[3]), want(&checked));
        // refused, nowhere else
        let mut refused = vec![
            ("plate", Fact),
            ("refused:0", Problem),
            ("refused:1", Problem),
            ("refused_works", Problem),
        ];
        refused.extend(parts);
        assert_eq!(kinds(&all[4]), want(&refused));
        // refused, works on another plate
        let mut refused_works = refused.clone();
        refused_works[3] = ("refused_works", Note);
        assert_eq!(kinds(&all[5]), want(&refused_works));
        // blocked, works on another plate (works_on)
        assert_eq!(kinds(&all[6]), want(&[("plate", Problem), ("works", Note)]));
        // blocked by a part, works nowhere; the part's own block says more
        assert_eq!(
            kinds(&all[7]),
            want(&[
                ("plate", Problem),
                ("works", Problem),
                ("part:sleeve", Problem)
            ])
        );
        // blocked with no plate chosen
        assert_eq!(
            kinds(&all[8]),
            want(&[("plate", Problem), ("part:sleeve", Problem)])
        );
        assert_eq!(
            other_settings_rows()
                .unwrap()
                .into_iter()
                .map(|row| row.kind)
                .collect::<Vec<_>>(),
            [Question]
        );
        // The kind is said by name on the wire.
        assert_eq!(serde_json::to_value(Fact).unwrap(), "fact");
    }

    #[test]
    fn the_assistant_lines_keep_codes_keys_and_rule_ids_with_the_sentences() {
        let all = verdicts();
        let planned = lines(&all[1]).unwrap();
        assert_eq!(
            planned[0],
            "Planned on the Textured PEI plate: supports off, may be switched on, an outer \
             brim of 5 mm, adhesion level 1 (SUP-2, AD-3, LVL-1)."
        );
        assert_eq!(planned[3], "lid: longest bridge 12.5 mm.");
        let refused = lines(&all[4]).unwrap();
        assert_eq!(
            refused[1],
            "A slice refuses outer_wall_speed (setting_unmeasured): the outer wall speed limit \
             of 100 mm/s."
        );
        assert_eq!(
            lines(&all[6]).unwrap(),
            [
                format!("Not planned on the Cool Plate: plate_material_conflict. {CONFLICT}"),
                "The Textured PEI plate plans it: choose that plate in the settings.".to_owned(),
            ]
        );
        let tall = lines(&all[7]).unwrap();
        assert!(tall[0].starts_with(
            "Not planned on the Cool Plate: tall_part_unmeasured, because of tower. The tallest"
        ));
        assert_eq!(
            tall.last().unwrap(),
            &format!("sleeve alone: not planned (plate_material_conflict). {CONFLICT}")
        );
    }

    fn guess(
        label: &str,
        value: f64,
        note: Option<&str>,
        requirement: Option<&str>,
    ) -> crate::guesses::Guess {
        crate::guesses::Guess {
            label: label.into(),
            value: Some(value),
            unit: "mm".into(),
            note: note.map(Into::into),
            requirement: requirement.map(Into::into),
            name: None,
        }
    }

    /// A guess a requirement rests on is a `question` row of the verdict and of the summary,
    /// in the contract's order, six at most and the rest counted; a verdict or a summary
    /// never opens with a plain fact while one is open, and a problem keeps its place first.
    #[test]
    fn a_guess_a_requirement_rests_on_is_a_question_row_before_any_fact() {
        let mut guesses = vec![
            guess(
                "Camera width",
                60.0,
                Some("width of the bump, to where the back is flat"),
                Some("camera_opening"),
            ),
            guess("Lip", 2.0, None, None),
            guess("Camera height", 20.5, None, Some("camera_opening")),
        ];
        let all = verdicts();
        // Planned: the guesses come first, as questions; the plan's rows follow unchanged.
        let planned = with_guesses(rows(&all[1]).unwrap(), &guesses);
        let head: Vec<(&str, RowKind, &str)> = planned
            .iter()
            .take(3)
            .map(|row| (row.key.as_str(), row.kind, row.text.as_str()))
            .collect();
        assert_eq!(
            head,
            [
                (
                    "guess:0",
                    RowKind::Question,
                    "Camera width 60 mm is Hotend's guess. Measure the real thing it stands for. \
                     Note: width of the bump, to where the back is flat."
                ),
                (
                    "guess:1",
                    RowKind::Question,
                    "Camera height 20.5 mm is Hotend's guess. Measure the real thing it stands \
                     for."
                ),
                (
                    "plate",
                    RowKind::Fact,
                    rows(&all[1]).unwrap()[0].text.as_str()
                ),
            ]
        );
        assert_eq!(planned[2..], rows(&all[1]).unwrap()[..]);
        // The guess no requirement lists has no row here.
        assert!(planned.iter().all(|row| !row.text.starts_with("Lip")));
        // Blocked: the problem stays first, the guesses come right after it.
        let blocked = with_guesses(rows(&all[6]).unwrap(), &guesses);
        let kinds: Vec<(&str, RowKind)> = blocked
            .iter()
            .map(|row| (row.key.as_str(), row.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("plate", RowKind::Problem),
                ("guess:0", RowKind::Question),
                ("guess:1", RowKind::Question),
                ("works", RowKind::Note)
            ]
        );
        // Without guesses, or without rows, nothing changes.
        assert_eq!(
            with_guesses(rows(&all[1]).unwrap(), &[]),
            rows(&all[1]).unwrap()
        );
        assert!(with_guesses(Vec::new(), &guesses).is_empty());
        // Six at most, picked by turns between the questions with no size behind them and
        // the guessed sizes (a question first), then one row that counts the rest.
        for index in 0..7 {
            guesses.push(guess(
                &format!("Extra {index}"),
                1.0,
                Some("the hole"),
                Some("holes"),
            ));
        }
        // A question with no size behind it is a row of its own text.
        guesses.insert(
            3,
            crate::guesses::Guess {
                label: "Sample phone (invented): Does a plug go into the USB-C receptacle?".into(),
                value: None,
                unit: String::new(),
                note: None,
                requirement: Some("sample_phone_usb_c".into()),
                name: None,
            },
        );
        guesses.push(crate::guesses::Guess {
            label: "Sample phone (invented): Does the camera plateau fit the opening?".into(),
            value: None,
            unit: String::new(),
            note: None,
            requirement: Some("sample_phone_camera_plateau".into()),
            name: None,
        });
        let asked = guess_rows(&guesses).unwrap();
        assert_eq!(asked.len(), 7);
        assert_eq!(
            asked[0].text,
            "Sample phone (invented): Does a plug go into the USB-C receptacle?"
        );
        assert!(asked[1].text.starts_with("Camera width 60 mm"));
        assert_eq!(
            asked[2].text,
            "Sample phone (invented): Does the camera plateau fit the opening?"
        );
        assert!(asked[3].text.starts_with("Camera height 20.5 mm"));
        assert!(asked[4].text.starts_with("Extra 0 1 mm"));
        assert!(asked[5].text.starts_with("Extra 1 1 mm"));
        assert_eq!(asked[5].key, "guess:5");
        assert_eq!(asked[6].key, "guess:more");
        assert_eq!(asked[6].text, "And 5 more guesses.");
        for row in &asked {
            assert_eq!(row.kind, RowKind::Question);
            assert_eq!(says_never(&row.text), None, "{row:?}");
            assert_eq!(machine_token(&row.text, &[]), None, "{row:?}");
            assert!(!row.text.to_lowercase().contains("will fit"), "{row:?}");
        }
    }

    /// A blocked verdict on the Cool Plate with `sentence`, named for a part of the longest
    /// model name, with a plate that works.
    fn blocked_with(sentence: &str, code: &str, plate: &str, works_on: &str) -> Printability {
        let mut verdict = Printability::not_judged();
        verdict.status = VerdictStatus::Blocked;
        verdict.plate_type = Some(plate.into());
        verdict.blocked = Some(Blocked {
            code: code.into(),
            part: Some("p".repeat(32)),
            sentence: sentence.into(),
        });
        verdict.works_on = Some(works_on.into());
        verdict
    }

    /// The plan's sentence can be as long as a verdict keeps (1,000 bytes), here of two-byte
    /// characters: the block still holds at most 1,024 bytes, cut at a character boundary.
    #[test]
    fn the_block_holds_its_byte_limit_whatever_the_sentence() {
        let sentence = "é".repeat(500);
        assert_eq!(sentence.len(), 1000);
        let verdict = blocked_with(&sentence, "plate_material_conflict", "cool", "textured-pei");
        let text = block(&verdict).unwrap();
        assert!(text.len() <= MAX_BLOCK_BYTES, "{}", text.len());
        assert!(std::str::from_utf8(text.as_bytes()).is_ok());
        assert!(text.starts_with("print verdict:\nNot planned on the Cool Plate"));
        assert!(text.ends_with("…\n"), "{text}");
        // A sentence over the cap, of three- and four-byte characters too.
        for one in ["€", "𝄞", "a"] {
            let long = one.repeat(2000);
            let text = block(&blocked_with(&long, "x", "cool", "textured-pei")).unwrap();
            assert!(text.len() <= MAX_BLOCK_BYTES, "{one}: {}", text.len());
        }
    }

    /// Every block sentence of the catalogue, with its longest fill-ins, fits the block whole,
    /// with the line of the plate that works.
    #[test]
    fn every_block_sentence_fits_the_block_whole_with_the_plate_that_works() {
        let book = RuleBook::builtin().unwrap();
        let catalogue = book.catalogue();
        let longest_plate = hotend_settings::model::PlateType::TOKENS
            .iter()
            .max_by_key(|token| catalogue.plate_word(token).unwrap().len())
            .unwrap();
        let longest_word = catalogue
            .table_words("intent")
            .chain(catalogue.table_words("plate"))
            .map(str::len)
            .max()
            .unwrap();
        let mut seen = 0;
        for (id, template) in catalogue.notice_templates() {
            // Every place filled with more than it can hold: a word place with 64 bytes (more
            // than any catalogue word or material id), a number with 12, a date with 10.
            let mut sentence = String::new();
            let mut rest = template;
            while let Some(open) = rest.find('{') {
                sentence.push_str(&rest[..open]);
                let close = open + rest[open..].find('}').unwrap();
                let place = &rest[open + 1..close];
                sentence.push_str(&match place {
                    "date" => "2026-12-01".to_owned(),
                    "family" | "plate" | "intent" | "instead" | "nozzle" => {
                        "w".repeat(64.max(longest_word))
                    }
                    _ => "-99999999.99".to_owned(),
                });
                rest = &rest[close + 1..];
            }
            sentence.push_str(rest);
            let verdict = blocked_with(&sentence, id, longest_plate, longest_plate);
            let text = block(&verdict).unwrap();
            assert!(text.len() <= MAX_BLOCK_BYTES, "{id}: {}", text.len());
            assert!(text.contains(&sentence), "{id} is cut: {text}");
            let works = catalogue
                .verdict(
                    "works_on",
                    &[(
                        "plate",
                        V::Text(catalogue.plate_word(longest_plate).unwrap()),
                    )],
                )
                .unwrap();
            assert!(text.contains(&works), "{id}: no plate that works: {text}");
            seen += 1;
        }
        assert_eq!(seen, hotend_settings::explain::NOTICES.len());
    }

    #[test]
    fn the_block_is_cut_at_a_whole_part_with_the_parts_left_out_counted() {
        let mut many = verdicts()[1].clone();
        let part = many.parts[0].clone();
        many.parts = (0..40)
            .map(|index| PartLine {
                part: format!("part_{index}"),
                ..part.clone()
            })
            .collect();
        let text = block(&many).unwrap();
        assert!(text.len() <= MAX_BLOCK_BYTES, "{}", text.len());
        assert!(text.starts_with("print verdict:\nPlanned on the Textured PEI plate:"));
        let last = text.lines().last().unwrap();
        let shown = text.lines().filter(|line| line.contains(" alone:")).count();
        let bridges = text
            .lines()
            .filter(|line| line.contains("longest bridge"))
            .count();
        assert_eq!(shown, bridges);
        assert!(shown > 0);
        assert_eq!(last, format!("And {} more parts.", 40 - shown));
        assert!(text.ends_with('\n'));
    }
}
