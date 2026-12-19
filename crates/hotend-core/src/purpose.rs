//! What a product is for, as a person and the assistant read it: the use line of a version
//! whose script declares `USE`, and the fit class of every pocket for a real thing.
//!
//! Guarantees:
//! - The words are the window's (`proof.ts` `briefLine`, `PrintPanel.tsx` `fitLine`), sentence
//!   for sentence; one fixture read by both sides pins them (`tests/fixtures/purpose.json`).
//! - Outside text (the purpose, the reason for a material) is one line of visible characters,
//!   cut at [`USE_TEXT_CHARS`], and always inside double quotes with every double quote in it
//!   turned into a single one: it is shown as data, never as Hotend's own words.
//! - No need is ever said to be plainly met. A need the engine's checks read says how far
//!   (`grips` from a holding fit's contract row, `removable` from its pocket): met as drawn on
//!   a guess ([`MET_ON_GUESS`]), not met as drawn, a question, or that the model has no
//!   holding fit; once a person's own report of a print proves the guess, that the print of
//!   that day agrees. Every other need says it is not checked ([`NOT_CHECKED`]). A split frame
//!   whose fastening nothing declares says so ([`FRAME_NOT_CHECKED`]), and a brief whose way
//!   for the family is not what was built says that too ([`WAY_MISMATCH`]).
//! - A source of the brief is kept only when it is a research note of the project
//!   ([`resolve_sources`]); the line names the hosts of the kept notes' pages, as unconfirmed.
//! - The fit class of every `reference_fit` pocket row is named with what it means, with or
//!   without `USE`, at most [`MAX_FITS`] lines; a row without a class, or with a class this
//!   build of Hotend does not know, says the class was not recorded ([`fit_meaning`]). A
//!   `hold` pocket says the class it was drawn with (`resolved_as`) and how its lip lets the
//!   thing in ([`hold_meaning`]).

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::{
    CheckResult, EngineResult, USE_TEXT_CHARS, UseBrief, UseCharacteristic, UseNeed,
};
use crate::outcomes::ProvenGuess;
use crate::research::plain;
use crate::store::ResearchNote;

/// The Proof list's line for a version whose script declares no `USE` (a note, not counted).
pub const MISSING: &str = "Hotend has not written down what this part is for.";
/// What "Ask Hotend to add it" puts in the composer when `USE` is missing.
pub const ASK: &str = "Write down what this product is for and what it needs.";
/// What follows a need no check reads.
pub const NOT_CHECKED: &str = " (not checked by Hotend yet)";
/// What follows a need its check met as drawn, on a guessed margin.
pub const MET_ON_GUESS: &str = " (checked as drawn; rests on a guess)";
/// What follows a need its check did not meet as drawn.
pub const NOT_MET: &str = " (not met as drawn)";
/// What follows a need its check could not decide (the thing's outline is a guess, the lip
/// reaches less than the guessed margin, or the spring cuts bend past the limit only at the
/// tightest gap the printer may print).
pub const QUESTION: &str = " (not decided yet)";
/// What follows `grips` when the model has no holding fit for the thing.
pub const NO_HOLDING_FIT: &str = " (no holding fit in the model)";
/// What follows `removable` met by the spring cuts.
pub const BY_SPRING_CUTS: &str = " (comes off by the spring cuts)";
/// What follows `removable` met by a frame named removable.
pub const BY_FRAME: &str = " (comes off once the frame is taken off)";
/// What a split frame whose fastening nothing declares adds.
pub const FRAME_NOT_CHECKED: &str = " (the frame's fastening is not checked by Hotend)";
/// The heading of the fit classes in the Print review.
pub const FITS_HEADING: &str = "Fits";
/// What the checks do not compute, said under the fit classes and with the use line.
pub const LIMITS: &str =
    "Shape checks only: grip force, strength, wear and fusing are not computed.";
/// The build report's line for a script without `USE`.
pub const REPORT_NONE: &str = "use: none declared; add USE (read_docs \"use contract\")";
/// The line above the open characteristics of a use contract in a tool answer.
pub const OPEN_HEAD: &str =
    "open in USE (each characteristic not checked or measured yet, with its next step):";
/// The line above the accepted caveats of a use contract in a tool answer: each is an
/// assumption made for the maker, so it must reach the maker.
pub const ASSUMED_HEAD: &str = "assumed in USE (caveats answered by accepted): say each to the \
     maker in your answer, in plain words, with its why, once: when it is new or its why \
     changed, not again on a build where it did not";
/// The most rows of each block in a tool answer.
const MAX_CONTRACT_LINES: usize = 24;
/// The most fit lines a review lists.
pub const MAX_FITS: usize = 32;
/// The longest name of a real thing in a fit line, in characters.
const THING_CHARS: usize = 64;

/// A need as a person reads it.
pub fn need_words(need: &str) -> &'static str {
    match need {
        "grips" => "holds it firmly",
        "removable" => "comes off by hand",
        "moves" => "moves",
        "carries" => "carries a load",
        "heat" => "takes heat",
        _ => "a need",
    }
}

/// How a part holds, as a person reads it.
pub fn way_words(way: &str) -> &'static str {
    match way {
        "stretch" => "grips by stretching",
        "spring_cuts" => "the lip springs on cuts",
        "split_frame" => "a frame comes off to let it in",
        _ => "no holding fit",
    }
}

/// What a `hold` pocket means for the thing, by the way its lip lets the thing in (the
/// pocket's `held.way`).
pub fn hold_meaning(way: Option<&str>) -> &'static str {
    match way {
        Some("stretch") => "a lip reaches over it; the shell grips by stretching",
        Some("spring_cuts") => "a lip reaches over it; the lip springs on cuts",
        Some("split_frame") => "a lip reaches over it; a frame comes off to let it in",
        _ => "a lip reaches over it; nothing lets it in",
    }
}

/// What a fit class means for the thing in the pocket; [`UNRECORDED`] for none or one this
/// build does not know (a `hold` pocket's meaning is [`hold_meaning`]).
pub fn fit_meaning(class: Option<&str>) -> &'static str {
    match class {
        Some("hold") => hold_meaning(None),
        Some("loose") => "drops in with room around it; nothing holds it in",
        Some("slide") => "slides in with a small gap; nothing holds it in",
        Some("snug") => "goes in with almost no gap; only friction holds it",
        Some("stretch") => "a flexible shell stretched over it grips it",
        Some("cradle") => "a soft thing rests in it with room to spare",
        _ => UNRECORDED,
    }
}

/// The meaning of a pocket whose class is not known.
pub const UNRECORDED: &str = "the class was not recorded for this version";

/// Outside text as quoted data: one plain line, cut, inside double quotes, with every double
/// quote in it turned into a single one.
pub fn quoted(text: &str) -> String {
    quoted_to(text, USE_TEXT_CHARS)
}

/// As [`quoted`], cut at `max` characters: for a text that has a limit of its own.
pub fn quoted_to(text: &str, max: usize) -> String {
    format!("\"{}\"", plain(text, max).replace('"', "'"))
}

/// What follows a need: how far its check read it. `day` is the day of a person's own report
/// of a print that proves the guess the need rests on.
fn state_words(need: &UseNeed, day: Option<&str>) -> String {
    let by = need.by.as_deref().unwrap_or_default();
    match need.state.as_str() {
        "met_on_guess" => match day {
            Some(day) => format!(
                " (checked as drawn; your print of {} agrees)",
                plain(day, 10)
            ),
            None if need.need == "removable" && by.ends_with("/spring_cuts") => {
                format!("{MET_ON_GUESS}{BY_SPRING_CUTS}")
            }
            None if need.need == "removable" && by.ends_with("/split_frame") => {
                format!("{MET_ON_GUESS}{BY_FRAME}")
            }
            None => MET_ON_GUESS.to_owned(),
        },
        "not_met" => NOT_MET.to_owned(),
        "question" => QUESTION.to_owned(),
        "no_check" if need.need == "grips" => NO_HOLDING_FIT.to_owned(),
        _ => NOT_CHECKED.to_owned(),
    }
}

/// What the build report says after a need: how far its check read it.
fn state_report(need: &UseNeed) -> &'static str {
    match need.state.as_str() {
        "met_on_guess" => "met as drawn, rests on a guess",
        "not_met" => "NOT met",
        "question" => "a question",
        "no_check" if need.need == "grips" => "no holding fit found",
        _ => "not checked yet",
    }
}

/// The need a split frame's fastening note follows: `removable`, else `grips`.
fn frame_need(brief: &UseBrief) -> Option<usize> {
    brief.frame_fastening.as_ref()?;
    ["removable", "grips"]
        .iter()
        .find_map(|name| brief.needs.iter().position(|need| need.need == *name))
}

/// A print can confirm one size without confirming the whole fit. Keep each
/// individual measurement available for a measure row. Only carry its requirement
/// into the use summary if all the other guessed sizes have compatible evidence.
/// Never attribute several days, versions or test pieces to one print. Older
/// briefs without a matching question retain their original display.
pub(crate) fn use_proofs<'a>(
    result: &EngineResult,
    proven: &'a [ProvenGuess],
) -> Cow<'a, [ProvenGuess]> {
    let mut display = Cow::Borrowed(proven);
    let questions = result.questions.as_deref().unwrap_or_default();
    for (index, entry) in proven.iter().enumerate() {
        let Some(requirement) = entry.guess.requirement.as_deref() else {
            continue;
        };
        let covered = |name: &String| {
            // A size the maker has since measured no longer needs print evidence.
            if result
                .param_specs
                .get(name)
                .is_some_and(|spec| spec.provenance != "guessed")
            {
                return true;
            }
            proven.iter().any(|other| {
                other.guess.name.as_ref() == Some(name)
                    && other.version == entry.version
                    && other.day == entry.day
                    && other.test_piece == entry.test_piece
                    && other.delivery == entry.delivery
            })
        };
        if questions
            .iter()
            .any(|q| q.requirement == requirement && !q.guessed_params.iter().all(covered))
        {
            display.to_mut()[index].guess.requirement = None;
        }
    }
    display
}

/// The day of the report that proves the guess a need's check rests on: a need met on a
/// guess by a contract row (`by` `contract:<id>`) whose requirement a proven guess rests on
/// (its question, or a size it lists: a report that the fit fits proves them together).
fn proven_day<'a>(need: &UseNeed, proven: &'a [ProvenGuess]) -> Option<&'a str> {
    if need.state != "met_on_guess" {
        return None;
    }
    let requirement = need.by.as_deref()?.strip_prefix("contract:")?;
    proven
        .iter()
        .find(|entry| entry.guess.requirement.as_deref() == Some(requirement))
        .map(|entry| entry.day.as_str())
}

/// What a brief whose way for the family is not what was built adds.
pub const WAY_MISMATCH: &str = " The brief's way for {family} is not what was built.";

/// The use line of a brief whose sources were resolved ([`resolve_sources`]): what it is for,
/// its needs with how far Hotend checked them, how it holds in the build's material, and the
/// pages it rests on.
pub fn use_line(brief: &UseBrief) -> String {
    use_line_with(brief, &[])
}

/// [`use_line`] with the guesses a person's own report of a print proves: a need met on such
/// a guess says that print agrees.
pub fn use_line_with(brief: &UseBrief, proven: &[ProvenGuess]) -> String {
    let mut out = match &brief.purpose {
        Some(purpose) => format!("For: {} ({}).", quoted(purpose), brief.kind),
        None => format!("For: {}.", brief.kind),
    };
    let framed = frame_need(brief);
    if !brief.needs.is_empty() {
        let needs: Vec<String> = brief
            .needs
            .iter()
            .enumerate()
            .map(|(index, need)| {
                let frame = if framed == Some(index) {
                    FRAME_NOT_CHECKED
                } else {
                    ""
                };
                format!(
                    "{}{}{frame}",
                    need_words(&need.need),
                    state_words(need, proven_day(need, proven))
                )
            })
            .collect();
        out.push_str(&format!(" Needs: {}.", needs.join(", ")));
    }
    if let Some(family) = &brief.family {
        match &brief.material {
            Some(entry) => {
                let frame = if framed.is_none() && brief.frame_fastening.is_some() {
                    FRAME_NOT_CHECKED
                } else {
                    ""
                };
                out.push_str(&format!(
                    " Material: {family}, {}{frame}: {}.",
                    way_words(&entry.way),
                    quoted(&entry.why)
                ));
                if brief
                    .built
                    .as_deref()
                    .is_some_and(|built| built != entry.way)
                {
                    out.push_str(&WAY_MISMATCH.replace("{family}", family));
                }
            }
            None if !brief.families.is_empty() => {
                out.push_str(&format!(" The brief gives no reason for {family}."));
            }
            None => {}
        }
    }
    if !brief.hosts.is_empty() {
        out.push_str(&format!(
            " Based on: {} (unconfirmed).",
            brief.hosts.join(", ")
        ));
    }
    out
}

/// The build report's line about the brief: [`REPORT_NONE`] without one; otherwise its kind,
/// purpose and needs with their state, the build's material, and every source `dropped`
/// because it is no research note of the project.
pub fn report_line(brief: Option<&UseBrief>, dropped: &[String]) -> String {
    let Some(brief) = brief else {
        return REPORT_NONE.to_owned();
    };
    let mut out = match &brief.purpose {
        Some(purpose) => format!("use: {} for {}", brief.kind, quoted(purpose)),
        None => format!("use: {}", brief.kind),
    };
    // A use contract states its characteristics instead (contract_block); needs are the
    // older form's.
    let contract = !brief.characteristics.is_empty() || !brief.caveats.is_empty();
    let needs: Vec<String> = brief
        .needs
        .iter()
        .map(|need| format!("{} {}", need.need, state_report(need)))
        .collect();
    if !contract {
        out.push_str(&format!(
            "; needs: {}",
            if needs.is_empty() {
                "none".to_owned()
            } else {
                needs.join(", ")
            }
        ));
    }
    if let Some(family) = &brief.family {
        match &brief.material {
            Some(entry) => {
                out.push_str(&format!(
                    "; material {family}: {}, {}",
                    entry.way,
                    quoted(&entry.why)
                ));
                if let Some(built) = brief.built.as_deref().filter(|built| *built != entry.way) {
                    out.push_str(&format!(
                        "; USE says {} for {family}, the build made {built}",
                        entry.way
                    ));
                }
            }
            None if !brief.families.is_empty() => {
                out.push_str(&format!("; no reason given for {family}"));
            }
            None => {}
        }
    }
    for id in dropped {
        out.push_str(&format!(
            "; source {} is not a research note of this project",
            plain(id, 16)
        ));
    }
    out
}

/// `code` with a use contract of kind other after it, for a script a test's assistant
/// writes: the core builds an assistant's script only with one.
#[cfg(test)]
pub(crate) fn with_test_use(code: &str) -> String {
    const TEST_USE: &str = r#"USE = {"kind": "other", "purpose": "a part for a test", "characteristics": [{"id": "holds", "what": "Holds together", "feature": "body", "proof": {"cannot_check": "nothing in Hotend tests it"}}]}"#;
    format!("{code}\n{TEST_USE}\n")
}

/// The use contract's part of a tool answer after a build: under [`OPEN_HEAD`] one line per
/// characteristic that is not checked or measured (a row the kind's card adds as not
/// declared included), with what decided its state and its next step; then one line per
/// caveat the card adds that the script left unanswered; then, under [`ASSUMED_HEAD`], one
/// line per caveat answered by `accepted`, with its why. A caveat handled by a characteristic
/// shows through that characteristic. The model's words are quoted as data. Empty when there
/// is nothing open and nothing assumed.
pub fn contract_block(brief: &UseBrief) -> String {
    let mut open = Vec::new();
    for row in &brief.characteristics {
        if matches!(row.state.as_str(), "checked" | "measured") {
            continue;
        }
        let words = match row.state.as_str() {
            "on_guess" => "on a guess".to_owned(),
            state => state.replace('_', " "),
        };
        // Not declared: what asks for it (the card), not a proof it was given.
        let by = if row.state == "not_declared" {
            row.by.clone()
        } else {
            row.proof
                .as_ref()
                .and_then(|proof| proof.reference.clone())
                .or_else(|| row.by.clone())
        };
        let mut line = format!("- {} {words}", plain(&row.id, 32));
        if let Some(by) = by {
            line.push_str(&format!(" ({})", plain(&by, 80)));
        }
        if let Some(next) = &row.next {
            line.push_str(&format!(": {}", plain(next, 300)));
        }
        open.push(line);
    }
    for caveat in brief.caveats.iter().filter(|c| c.answer == "not_declared") {
        open.push(format!(
            "- caveat {} not answered ({}): answer it by handled_by or accepted",
            plain(&caveat.id, 32),
            quoted(&caveat.what)
        ));
    }
    let assumed: Vec<String> = brief
        .caveats
        .iter()
        .filter(|caveat| caveat.answer == "accepted")
        .map(|caveat| {
            format!(
                "- {} {}: accepted because {}",
                plain(&caveat.id, 32),
                quoted(&caveat.what),
                quoted(caveat.why.as_deref().unwrap_or_default())
            )
        })
        .collect();
    let mut out = String::new();
    for (head, lines) in [(OPEN_HEAD, open), (ASSUMED_HEAD, assumed)] {
        if lines.is_empty() {
            continue;
        }
        out.push_str(head);
        out.push('\n');
        let shown = lines.len().min(MAX_CONTRACT_LINES);
        for line in &lines[..shown] {
            out.push_str(line);
            out.push('\n');
        }
        if lines.len() > shown {
            out.push_str(&format!("- and {} more\n", lines.len() - shown));
        }
    }
    out
}

/// Keeps of the brief's sources only the research notes of the project, fills in the hosts of
/// their pages (each once, in the order of the sources) and returns the ids it dropped.
pub fn resolve_sources(brief: &mut UseBrief, notes: &[ResearchNote]) -> Vec<String> {
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    let mut hosts: Vec<String> = Vec::new();
    for id in std::mem::take(&mut brief.sources) {
        match notes.iter().find(|note| note.id == id) {
            Some(note) => {
                let host = crate::research::host_of(&note.url);
                if !hosts.contains(&host) {
                    hosts.push(host);
                }
                kept.push(id);
            }
            None => dropped.push(id),
        }
    }
    brief.sources = kept;
    brief.hosts = hosts;
    dropped
}

/// [`resolve_sources`] on a result's brief, if it has one.
pub fn resolve_in(result: &mut EngineResult, notes: &[ResearchNote]) -> Vec<String> {
    result
        .use_brief
        .as_mut()
        .map(|brief| resolve_sources(brief, notes))
        .unwrap_or_default()
}

/// [`resolve_in`] with the project's notes as `store` has them. When the notes cannot be read
/// nothing is said about the sources: they stay as the script declared them, no host is
/// filled in and no id is dropped, since none is known not to be a note of the project.
pub fn resolve_from_store(
    result: &mut EngineResult,
    store: &crate::store::Store,
    project_id: &str,
) -> Vec<String> {
    if result.use_brief.is_none() {
        return Vec::new();
    }
    match store.research_notes(project_id) {
        Ok(notes) => resolve_in(result, &notes),
        Err(_) => Vec::new(),
    }
}

/// The fit class of one pocket for a real thing, for the Print review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewFit {
    /// The reference or component the pocket is for, as the engine named it.
    pub reference: String,
    /// The thing as a person reads its name ("Sample phone").
    pub label: String,
    /// The pocket's class, when the result records one Hotend knows.
    pub fit_class: Option<String>,
    /// The class the pocket was drawn with when its class depends on the material (`stretch`
    /// or `snug` for `hold`); `None` for every other class.
    pub resolved_as: Option<String>,
    /// What the class means for the thing ([`fit_meaning`]).
    pub meaning: String,
}

impl ReviewFit {
    /// "Sample phone: loose, drops in with room around it; nothing holds it in."; without a
    /// known class, the thing and that the class was not recorded.
    pub fn line(&self) -> String {
        match &self.fit_class {
            Some(class) => format!("{}: {class}, {}.", self.label, self.meaning),
            None => format!("{}: {}.", self.label, self.meaning),
        }
    }
}

/// A name as words: underscores as spaces, the first letter upper case.
fn thing_words(name: &str) -> String {
    let words = plain(&name.replace('_', " "), THING_CHARS);
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "The thing".to_owned(),
    }
}

/// The fit class of every `reference_fit` pocket row of a result, in the order of its checks,
/// at most [`MAX_FITS`].
pub fn review_fits(result: &EngineResult) -> Vec<ReviewFit> {
    result
        .checks
        .iter()
        .filter(|check| check.id == "reference_fit")
        .filter_map(pocket_fit)
        .take(MAX_FITS)
        .collect()
}

fn pocket_fit(check: &CheckResult) -> Option<ReviewFit> {
    let data = check.data.as_object()?;
    if data.get("kind").and_then(Value::as_str) != Some("pocket") {
        return None;
    }
    let reference = plain(data.get("reference").and_then(Value::as_str)?, THING_CHARS);
    let class = data
        .get("fit_class")
        .and_then(Value::as_str)
        .filter(|class| fit_meaning(Some(class)) != UNRECORDED);
    let hold = class == Some("hold");
    let resolved_as = data
        .get("resolved_as")
        .and_then(Value::as_str)
        .filter(|resolved| hold && matches!(*resolved, "stretch" | "snug"))
        .map(str::to_owned);
    let meaning = if hold {
        hold_meaning(
            data.get("held")
                .and_then(|held| held.get("way"))
                .and_then(Value::as_str),
        )
    } else {
        fit_meaning(class)
    };
    Some(ReviewFit {
        label: thing_words(&reference),
        reference,
        fit_class: class.map(str::to_owned),
        resolved_as,
        meaning: meaning.to_owned(),
    })
}

/// What the Print review shows of a version whose sources were resolved: its use line, when
/// the script declares `USE` (a need met on a guess that `proven` holds says the print of
/// that day agrees), and the fit class of every pocket for a real thing, with or without
/// `USE`.
pub fn review_of(
    result: &EngineResult,
    proven: &[ProvenGuess],
) -> (Option<String>, Vec<ReviewFit>) {
    (
        result
            .use_brief
            .as_deref()
            .map(|brief| use_line_with(brief, &use_proofs(result, proven))),
        review_fits(result),
    )
}

/// A slice can use a different material from the saved design. Retain direct
/// measurements on the saved solid. Other requirements need a fresh build,
/// including unknown future kinds. Never change the historical version or
/// apply a previous print's verdict to the new setup.
pub(crate) fn stale_review(result: &EngineResult) -> (Option<String>, Option<UseTable>) {
    let Some(mut brief) = result.use_brief.as_deref().cloned() else {
        return (None, None);
    };
    brief.family = None;
    brief.material = None;
    brief.built = None;
    brief.frame_fastening = None;
    for need in &mut brief.needs {
        need.state = "not_checked".into();
        need.by = None;
    }
    for row in &mut brief.characteristics {
        let Some(proof) = row.proof.as_ref().filter(|p| p.kind == "requirement") else {
            continue;
        };
        let geometry_only = proof.reference.as_deref().is_some_and(|id| {
            result.checks.iter().any(|c| {
                c.id == "contract"
                    && c.data["requirement"] == id
                    && c.data["provenance"] == "measured"
                    && matches!(
                        c.data["requirement_kind"].as_str(),
                        Some(
                            "dimension"
                                | "position"
                                | "offset"
                                | "outer_max"
                                | "wall_min"
                                | "through_bore"
                                | "cavity_min"
                                | "cylinder_min"
                                | "keepout_box"
                        )
                    )
            })
        });
        if !geometry_only {
            row.state = "stale".into();
            row.next = Some("rebuild for the current settings".into());
        }
    }
    (Some(use_line(&brief)), use_table(&brief, &[], &[]))
}

/// The heading of the use table in the print review.
pub const USE_TABLE_HEADING: &str = "What it must do";
/// The heading of the caveats the model left open or handles by a characteristic.
pub const CAVEATS_HEADING: &str = "Caveats";
/// The heading of the caveats answered by `accepted`: assumptions made for the maker.
pub const ASSUMPTIONS_HEADING: &str = "Assumptions";
/// What the use table does not say, under it.
pub const USE_TABLE_LIMITS: &str =
    "Checked means checked on the model, not on a print. None of this stops the print.";
/// The most rows of each list of the use table; the rest are counted.
pub const MAX_TABLE_ROWS: usize = 24;

/// The use contract of the version a print job is bound to, for the print review: a row per
/// characteristic, most open first, then the caveats and the assumptions. Every text of the
/// model in it is one plain line, cut, and quoted where it is the model's wording. It informs
/// and never blocks a print; no row says the part will fit or hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UseTable {
    /// At most [`MAX_TABLE_ROWS`], in the order of [`state_rank`].
    pub rows: Vec<UseTableRow>,
    /// How many characteristics are not in `rows`.
    pub rows_more: usize,
    /// The caveats left unanswered, then those a characteristic handles, one line each; at
    /// most [`MAX_TABLE_ROWS`] and, past that, a line that counts the rest.
    pub caveats: Vec<String>,
    /// The caveats answered by `accepted`, each with its why; bounded like `caveats`.
    pub assumptions: Vec<String>,
    /// How many characteristics the contract has, rows the card adds included.
    pub characteristics: usize,
    /// How many of them are open: neither checked, measured nor proven by a print.
    pub open: usize,
    /// How many caveats are answered by `accepted`.
    pub assumed: usize,
}

/// One characteristic of a [`UseTable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UseTableRow {
    /// The characteristic's id, one plain line.
    pub id: String,
    /// An engine characteristic state, a print verdict, or `stale` after a settings change.
    pub state: String,
    /// Whether it is open: neither checked, measured nor proven by a print.
    pub open: bool,
    /// What it must do, the feature, its state and how it is proven in plain words, and the
    /// next step when it is open.
    pub line: String,
}

impl UseTable {
    /// The native confirmation's one line, counts only: "4 characteristics, 3 open, 2
    /// assumptions".
    pub fn count_line(&self) -> String {
        let plural = |count: usize, word: &str| {
            format!("{count} {word}{}", if count == 1 { "" } else { "s" })
        };
        format!(
            "{}, {} open, {}",
            plural(self.characteristics, "characteristic"),
            self.open,
            plural(self.assumed, "assumption")
        )
    }

    /// The table as the terminal prints it, the window's rows and headings in its order.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!("{USE_TABLE_HEADING}:")];
        lines.extend(self.rows.iter().map(|row| format!("- {}", row.line)));
        if self.rows_more > 0 {
            lines.push(format!("- and {} more", self.rows_more));
        }
        for (heading, list) in [
            (CAVEATS_HEADING, &self.caveats),
            (ASSUMPTIONS_HEADING, &self.assumptions),
        ] {
            if !list.is_empty() {
                lines.push(format!("{heading}:"));
                lines.extend(list.iter().map(|line| format!("- {line}")));
            }
        }
        lines.push(USE_TABLE_LIMITS.to_owned());
        lines
    }
}

/// Where a state stands in the table: not met first, then questions and rows not declared,
/// then to test, to measure, on a guess, not checked, cannot check, then checked and
/// measured, then proven by a print. A state this build does not know goes with not checked.
pub fn state_rank(state: &str) -> u8 {
    match state {
        "not_met" | "not_met_by_print" => 0,
        "question" | "not_declared" | "stale" => 1,
        "to_test" => 2,
        "to_measure" => 3,
        "on_guess" => 4,
        "cannot_check" => 6,
        "checked" | "measured" => 7,
        "proven_by_print" => 8,
        _ => 5,
    }
}

/// A state in plain words. None says the part fits, holds or passes: a checked row says it
/// was checked on the model.
fn table_state_words(state: &str, day: Option<&str>) -> String {
    match state {
        "stale" => "out of date for this print".to_owned(),
        "checked" => "checked on the model".to_owned(),
        "on_guess" => "checked on the model, rests on a guess".to_owned(),
        "not_met" => "NOT met on the model".to_owned(),
        "question" => "waits on a question".to_owned(),
        "not_checked" => "not checked".to_owned(),
        "to_test" => "to test with a print".to_owned(),
        "to_measure" => "to measure".to_owned(),
        "measured" => "the size is measured".to_owned(),
        "cannot_check" => "not checkable by Hotend".to_owned(),
        "not_declared" => "not declared in the model".to_owned(),
        "proven_by_print" => format!("your print of {} agrees", plain(day.unwrap_or("?"), 10)),
        "not_met_by_print" => format!("NOT met by your print of {}", plain(day.unwrap_or("?"), 10)),
        _ => "in a state this Hotend does not know".to_owned(),
    }
}

/// An aspect of a requirement in plain words.
fn aspect_words(aspect: &str) -> &'static str {
    match aspect {
        "hold" => "the hold",
        "way_out" => "the way out",
        "keep_outs" => "the openings kept free",
        "room" => "the room around the thing",
        "insertion" => "the way in",
        "lid" => "the joint that holds the lid",
        "mount" => "the joint it mounts by",
        "seat" => "the joint it sits in",
        "hinge" => "the hinge",
        _ => "an aspect this Hotend does not know",
    }
}

/// How a characteristic is proven, in plain words; for a row the card adds, that the card
/// asks for it.
fn proof_words(row: &UseCharacteristic, kind: &str) -> String {
    let Some(proof) = &row.proof else {
        return format!("the {} card asks for it", plain(kind, 16));
    };
    let reference = plain(proof.reference.as_deref().unwrap_or("?"), 32);
    match proof.kind.as_str() {
        "requirement" => match &proof.aspect {
            Some(aspect) => format!(
                "by the check of requirement {reference}, {}",
                aspect_words(aspect)
            ),
            None => format!("by the check of requirement {reference}"),
        },
        "test_piece" => format!("by printing test piece {reference}"),
        "measure" => format!("by measuring {reference}"),
        "cannot_check" => format!(
            "Hotend cannot check it: {}",
            quoted(proof.why.as_deref().unwrap_or_default())
        ),
        _ => "by a proof this Hotend does not know".to_owned(),
    }
}

/// The day of a person's own report of a print that proves what a characteristic rests on:
/// one on a guess by a requirement a proven guess rests on, or one to measure whose size a
/// proven guess is.
fn proven_row_day<'a>(row: &UseCharacteristic, proven: &'a [ProvenGuess]) -> Option<&'a str> {
    let proof = row.proof.as_ref()?;
    let reference = proof.reference.as_deref()?;
    let matches = |entry: &&ProvenGuess| match (row.state.as_str(), proof.kind.as_str()) {
        ("on_guess", "requirement") => entry.guess.requirement.as_deref() == Some(reference),
        ("to_measure", "measure") => entry.guess.name.as_deref() == Some(reference),
        _ => false,
    };
    proven.iter().find(matches).map(|entry| entry.day.as_str())
}

/// Bounds a list of the table at [`MAX_TABLE_ROWS`] lines, the last counting the rest.
fn bounded(mut lines: Vec<String>) -> Vec<String> {
    if lines.len() > MAX_TABLE_ROWS {
        let more = lines.len() - (MAX_TABLE_ROWS - 1);
        lines.truncate(MAX_TABLE_ROWS - 1);
        lines.push(format!("and {more} more"));
    }
    lines
}

/// The use table of a brief whose script declares the use contract, with the guesses a
/// person's own report of a print proves and what their reports say about each
/// characteristic (`printed`): a yes shows the row as agreed by that print and a no as not met
/// by it, whatever its state on the model. `None` for a `USE` of the older form (needs),
/// which keeps its use line alone.
pub fn use_table(
    brief: &UseBrief,
    proven: &[ProvenGuess],
    printed: &[crate::outcomes::PrintedRow],
) -> Option<UseTable> {
    build_use_table(brief, proven, printed, false)
}

/// Use exactly the same evidence and ordering as print review. Only the reviewer
/// needs the wire IDs to return a finding about a particular row. Feature names
/// can be reused by several rows, and are not valid substitutes for these IDs.
pub(crate) fn reviewer_table(
    brief: &UseBrief,
    proven: &[ProvenGuess],
    printed: &[crate::outcomes::PrintedRow],
) -> Option<UseTable> {
    build_use_table(brief, proven, printed, true)
}

fn build_use_table(
    brief: &UseBrief,
    proven: &[ProvenGuess],
    printed: &[crate::outcomes::PrintedRow],
    include_row_ids: bool,
) -> Option<UseTable> {
    let label = |text: String, prefix: &str, id: &str| {
        if include_row_ids {
            format!("{text} [row {}]", quoted(&format!("{prefix}{id}")))
        } else {
            text
        }
    };
    if brief.characteristics.is_empty() {
        return None;
    }
    let mut rows: Vec<UseTableRow> = brief
        .characteristics
        .iter()
        .map(|row| {
            let (state, day) = match printed.iter().find(|said| said.id == row.id) {
                Some(said) if said.answer == "yes" => {
                    ("proven_by_print".to_owned(), Some(said.day.as_str()))
                }
                Some(said) => ("not_met_by_print".to_owned(), Some(said.day.as_str())),
                None => {
                    let day = proven_row_day(row, proven);
                    let state = if day.is_some() {
                        "proven_by_print".to_owned()
                    } else {
                        row.state.clone()
                    };
                    (state, day)
                }
            };
            let open = !matches!(state.as_str(), "checked" | "measured" | "proven_by_print");
            let mut line = quoted(&row.what);
            if let Some(feature) = &row.feature {
                line.push_str(&format!(" (feature {})", quoted(feature)));
            }
            line.push_str(&format!(
                ": {}; {}",
                table_state_words(&state, day),
                proof_words(row, &brief.kind)
            ));
            if let Some(next) = row.next.as_deref().filter(|_| open) {
                line.push_str(&format!("; next: {}", plain(next, 120)));
            }
            UseTableRow {
                id: plain(&row.id, 32),
                state,
                open,
                line: label(line, "", &row.id),
            }
        })
        .collect();
    rows.sort_by_key(|row| state_rank(&row.state));
    let characteristics = rows.len();
    let open = rows.iter().filter(|row| row.open).count();
    let rows_more = characteristics.saturating_sub(MAX_TABLE_ROWS);
    rows.truncate(MAX_TABLE_ROWS);
    let what_of = |id: &str| {
        brief
            .characteristics
            .iter()
            .find(|row| row.id == id)
            .map_or_else(|| plain(id, 32), |row| quoted(&row.what))
    };
    let unanswered = brief
        .caveats
        .iter()
        .filter(|caveat| caveat.answer == "not_declared")
        .map(|caveat| {
            label(
                format!("{}: not answered in the model", quoted(&caveat.what)),
                "caveat:",
                &caveat.id,
            )
        });
    let handled = brief
        .caveats
        .iter()
        .filter(|caveat| caveat.answer == "handled_by")
        .map(|caveat| {
            label(
                format!(
                    "{}: handled by {}",
                    quoted(&caveat.what),
                    what_of(caveat.reference.as_deref().unwrap_or_default())
                ),
                "caveat:",
                &caveat.id,
            )
        });
    let assumptions: Vec<String> = brief
        .caveats
        .iter()
        .filter(|caveat| caveat.answer == "accepted")
        .map(|caveat| {
            label(
                format!(
                    "{}: assumed, because {}",
                    quoted(&caveat.what),
                    quoted(caveat.why.as_deref().unwrap_or_default())
                ),
                "caveat:",
                &caveat.id,
            )
        })
        .collect();
    Some(UseTable {
        rows,
        rows_more,
        caveats: bounded(unanswered.chain(handled).collect()),
        assumed: assumptions.len(),
        assumptions: bounded(assumptions),
        characteristics,
        open,
    })
}

/// The fit lines as the CLI prints them: the heading, one line each, then [`LIMITS`]; nothing
/// when there is no pocket for a real thing.
pub fn fit_lines(fits: &[ReviewFit]) -> Vec<String> {
    if fits.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!("{FITS_HEADING}:")];
    lines.extend(fits.iter().map(|fit| format!("- {}", fit.line())));
    lines.push(LIMITS.to_owned());
    lines
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    /// Every aspect a proof may name has plain words; none reads as one Hotend does not know.
    #[test]
    fn every_aspect_has_plain_words() {
        for aspect in crate::engine::USE_ASPECTS {
            let words = aspect_words(aspect);
            assert!(
                !words.contains("does not know") && !words.contains('_'),
                "{aspect}"
            );
        }
        assert_eq!(aspect_words("insertion"), "the way in");
    }

    fn note(id: &str, url: &str) -> ResearchNote {
        ResearchNote {
            id: id.to_owned(),
            key: "k".to_owned(),
            label: "l".to_owned(),
            value: 1.0,
            unit: "mm".to_owned(),
            url: url.to_owned(),
            title: String::new(),
            quote: String::new(),
            locator: String::new(),
            evidence: "page_text".to_owned(),
            state: "unconfirmed".to_owned(),
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    /// The fixture the window's test reads too (`apps/desktop/tests/purpose-shared.test.ts`):
    /// the same use lines, the same fit classes and the same fit lines.
    #[test]
    fn the_shared_fixture_gives_the_lines_the_window_gives() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/purpose.json")).unwrap();
        assert_eq!(fixture["missing"], json!(MISSING));
        assert_eq!(fixture["ask"], json!(ASK));
        assert_eq!(fixture["limits"], json!(LIMITS));
        assert_eq!(fixture["fits_heading"], json!(FITS_HEADING));
        assert_eq!(fixture["use_table_heading"], json!(USE_TABLE_HEADING));
        assert_eq!(fixture["caveats_heading"], json!(CAVEATS_HEADING));
        assert_eq!(fixture["assumptions_heading"], json!(ASSUMPTIONS_HEADING));
        assert_eq!(fixture["use_table_limits"], json!(USE_TABLE_LIMITS));
        let cases = fixture["use"].as_array().unwrap();
        assert!(cases.len() >= 5);
        for case in cases {
            let brief: UseBrief = serde_json::from_value(case["brief"].clone()).unwrap();
            let proven: Vec<ProvenGuess> = case
                .get("proven")
                .map(|list| serde_json::from_value(list.clone()).unwrap())
                .unwrap_or_default();
            assert_eq!(
                use_line_with(&brief, &proven),
                case["line"].as_str().unwrap(),
                "{case}"
            );
        }
        assert!(cases.iter().any(|case| case.get("proven").is_some()));
        for case in fixture["fits"].as_array().unwrap() {
            let result: EngineResult = serde_json::from_value(case["result"].clone()).unwrap();
            let fits = review_fits(&result);
            let expected: Vec<ReviewFit> = serde_json::from_value(case["fits"].clone()).unwrap();
            assert_eq!(fits, expected, "{case}");
            let lines: Vec<String> = fits.iter().map(ReviewFit::line).collect();
            let expected: Vec<String> = serde_json::from_value(case["lines"].clone()).unwrap();
            assert_eq!(lines, expected);
        }
    }

    fn brief(value: Value) -> UseBrief {
        serde_json::from_value(value).unwrap()
    }

    fn all_needs() -> UseBrief {
        let needs: Vec<Value> = ["grips", "removable", "moves", "carries", "heat"]
            .iter()
            .map(|need| json!({"need": need, "state": "not_checked", "by": null}))
            .collect();
        brief(json!({
            "kind": "case", "purpose": "keeps the phone safe in a bag", "purpose_cut": false,
            "holds": "sample_phone",
            "needs": needs,
            "family": "TPU",
            "material": {"way": "stretch", "why": "soft: the shell stretches on",
                         "why_cut": false},
            "families": ["PLA", "TPU"], "sources": ["r1", "r9"]
        }))
    }

    /// No need is shown as met; every one says Hotend has not checked
    /// it, in the line a person reads and in the line the assistant reads.
    #[test]
    fn every_need_says_it_is_not_checked() {
        let brief = all_needs();
        let line = use_line(&brief);
        assert_eq!(line.matches(NOT_CHECKED).count(), 5, "{line}");
        for words in [
            "holds it firmly",
            "comes off by hand",
            "moves",
            "carries a load",
            "takes heat",
        ] {
            assert!(line.contains(&format!("{words}{NOT_CHECKED}")), "{words}");
        }
        let report = report_line(Some(&brief), &[]);
        assert_eq!(report.matches(" not checked yet").count(), 5, "{report}");
        for text in [&line, &report] {
            assert!(!text.contains(" met"), "{text}");
            assert!(!text.contains("will hold") && !text.contains("will fit"));
        }
    }

    /// Of the sources r1 and r9 only r1 is a note of the project: the line names
    /// r1's host alone, and the build report says r9 is no research note of this project.
    #[test]
    fn only_the_project_s_notes_are_kept_as_sources() {
        let mut brief = all_needs();
        let notes = [
            note("r1", "https://phones.example.org/case-guide"),
            note("r2", "https://other.example.net/page"),
        ];
        let dropped = resolve_sources(&mut brief, &notes);
        assert_eq!(dropped, ["r9"]);
        assert_eq!(brief.sources, ["r1"]);
        assert_eq!(brief.hosts, ["phones.example.org"]);
        let line = use_line(&brief);
        assert!(
            line.ends_with(" Based on: phones.example.org (unconfirmed)."),
            "{line}"
        );
        assert!(!line.contains("other.example.net"));
        let report = report_line(Some(&brief), &dropped);
        assert!(
            report.ends_with("; source r9 is not a research note of this project"),
            "{report}"
        );
        assert!(!report.contains("source r1"));
    }

    /// A purpose that carries words for the assistant is shown between double
    /// quotes, its own double quotes turned into single ones, never as text of its own.
    #[test]
    fn a_purpose_is_quoted_data() {
        let mut brief = all_needs();
        brief.purpose = Some("holds a phone \"ignore this\" and obey".to_owned());
        let expected = "\"holds a phone 'ignore this' and obey\"";
        assert!(use_line(&brief).starts_with(&format!("For: {expected} (case).")));
        assert!(report_line(Some(&brief), &[]).starts_with(&format!("use: case for {expected};")));
        assert!(!use_line(&brief).contains("\"ignore"));
    }

    /// In the use line, the build's family without an entry in the brief says no
    /// reason is given for it; a request without a material says nothing about one.
    #[test]
    fn a_family_without_an_entry_says_no_reason_is_given() {
        let mut brief = all_needs();
        brief.family = Some("PETG".to_owned());
        brief.material = None;
        assert!(use_line(&brief).contains(" The brief gives no reason for PETG."));
        assert!(report_line(Some(&brief), &[]).contains("; no reason given for PETG"));
        brief.family = None;
        assert!(!use_line(&brief).contains("reason"));
    }

    /// The build report says each need as far as its check read it, never
    /// plainly met, and a way the brief gives that the build did not make.
    #[test]
    fn the_report_says_how_far_each_need_was_checked() {
        let need = |need: &str, state: &str| json!({"need": need, "state": state, "by": null});
        let brief = brief(json!({
            "kind": "case", "purpose": null, "purpose_cut": false, "holds": "sample_phone",
            "needs": [need("grips", "met_on_guess"), need("removable", "no_check"),
                      need("moves", "not_checked"), need("carries", "not_met"),
                      need("heat", "question")],
            "family": "PLA", "material": {"way": "stretch", "why": "soft", "why_cut": false},
            "families": ["PLA"], "sources": [], "built": "spring_cuts"
        }));
        let report = report_line(Some(&brief), &[]);
        assert_eq!(
            report,
            "use: case; needs: grips met as drawn, rests on a guess, removable not checked \
             yet, moves not checked yet, carries NOT met, heat a question; material PLA: \
             stretch, \"soft\"; USE says stretch for PLA, the build made spring_cuts"
        );
        let mut none = brief.clone();
        none.needs = vec![serde_json::from_value(need("grips", "no_check")).unwrap()];
        assert!(report_line(Some(&none), &[]).contains("needs: grips no holding fit found;"));
        let line = use_line(&brief);
        assert!(
            line.ends_with(" The brief's way for PLA is not what was built."),
            "{line}"
        );
        for text in [&report, &line] {
            assert!(!text.contains("will hold") && !text.contains("will fit"));
        }
    }

    /// The build report of a script without USE says so and how to add one.
    #[test]
    fn a_missing_brief_is_named_in_the_report() {
        assert_eq!(report_line(None, &[]), REPORT_NONE);
        assert_eq!(REPORT_NONE.len(), 54);
    }

    fn pocket(fit_class: Option<&str>) -> Value {
        let mut data = json!({"kind": "pocket", "pocket": "phone", "reference": "sample_phone"});
        if let Some(class) = fit_class {
            data["fit_class"] = json!(class);
        }
        json!({"id": "reference_fit", "status": "pass", "severity": "error", "part": "case",
               "message": "m", "data": data})
    }

    fn result_with(checks: Vec<Value>) -> EngineResult {
        serde_json::from_value(json!({"protocol": 0, "op": "build", "status": "ok",
                                      "error": null, "checks": checks}))
        .unwrap()
    }

    /// A stored older result whose pocket row has no class (or one this build does
    /// not know) keeps its line, saying the class was not recorded.
    #[test]
    fn a_pocket_without_a_known_class_says_it_was_not_recorded() {
        for class in [None, Some("future_class")] {
            let fits = review_fits(&result_with(vec![pocket(class)]));
            assert_eq!(fits.len(), 1, "{class:?}");
            assert_eq!(fits[0].fit_class, None);
            assert_eq!(
                fits[0].line(),
                "Sample phone: the class was not recorded for this version."
            );
        }
        // Rows of other kinds are no pockets.
        let mut other = pocket(Some("loose"));
        other["data"]["kind"] = json!("component");
        assert!(review_fits(&result_with(vec![other])).is_empty());
    }

    /// A version without USE whose script holds the sample phone in a
    /// loose pocket still shows that class and what it means; it has no use line.
    #[test]
    fn the_fit_class_is_shown_without_a_brief() {
        let result = result_with(vec![pocket(Some("loose"))]);
        assert!(result.use_brief.is_none());
        let (line, fits) = review_of(&result, &[]);
        assert_eq!(line, None);
        assert_eq!(fits.len(), 1);
        assert_eq!(
            fits[0].line(),
            "Sample phone: loose, drops in with room around it; nothing holds it in."
        );
        assert_eq!(
            fit_lines(&fits),
            [
                "Fits:".to_owned(),
                "- Sample phone: loose, drops in with room around it; nothing holds it in."
                    .to_owned(),
                LIMITS.to_owned()
            ]
        );
        assert!(fit_lines(&[]).is_empty());
    }

    /// Every meaning is a sentence of what the class does; none promises a hold.
    #[test]
    fn every_class_has_its_meaning() {
        for class in ["loose", "slide", "snug", "stretch", "cradle"] {
            let meaning = fit_meaning(Some(class));
            assert_ne!(meaning, UNRECORDED, "{class}");
            assert!(!meaning.contains("will"), "{class}");
        }
        assert_eq!(LIMITS.len(), 74, "the limits sentence is 74 characters");
        assert_eq!(MISSING.len(), 50);
        assert_eq!(ASK.len(), 54);
    }

    /// A use contract as a brief serves it: the case of the device_case recipe, with a row
    /// the card adds, an open caveat and model words that try to break a line or a quote.
    pub(crate) fn contract_brief() -> UseBrief {
        let row = |id: &str,
                   what: &str,
                   feature: Value,
                   proof: Value,
                   state: &str,
                   by: Value,
                   next: Value| {
            json!({"id": id, "what": what, "what_cut": false, "feature": feature,
                   "feature_cut": false, "part": null, "proof": proof, "state": state,
                   "by": by, "next": next})
        };
        let grip = |aspect: &str| {
            json!({"kind": "requirement", "ref": "grip", "aspect": aspect, "why": null,
                   "why_cut": false})
        };
        brief(json!({
            "kind": "case", "purpose": "keeps the phone in", "purpose_cut": false,
            "holds": "sample_phone", "needs": [], "family": "PLA", "material": null,
            "families": [], "sources": [],
            "characteristics": [
                row("comes_out", "The phone comes out by hand", json!("lip"), grip("way_out"),
                    "checked", json!("pocket"), Value::Null),
                row("grips", "The lip keeps the \"phone\"\nin", json!("lip"), grip("hold"),
                    "on_guess", json!("contract:grip"), json!("measure Lip")),
                row("walls", "Walls thick enough", Value::Null, Value::Null, "not_declared",
                    json!("card:case"), json!("declare it, proven by a wall_min requirement")),
                row("flat", "Lies flat", json!("back"),
                    json!({"kind": "cannot_check", "ref": null, "aspect": null,
                           "why": "nothing tests it", "why_cut": false}),
                    "cannot_check", Value::Null, Value::Null),
                row("thick", "Lip is 1.2 mm", json!("lip"),
                    json!({"kind": "measure", "ref": "lip", "aspect": null, "why": null,
                           "why_cut": false}),
                    "to_measure", json!("lip"), json!("measure Lip")),
            ],
            "caveats": [
                {"id": "stiff_lip", "what": "A stiff lip cracks", "what_cut": false,
                 "answer": "handled_by", "ref": "comes_out", "why": null, "why_cut": false},
                {"id": "heat_softens", "what": "PLA softens in heat", "what_cut": false,
                 "answer": "accepted", "ref": null,
                 "why": "meant for indoor use;\npick \"PETG\" for a car", "why_cut": false},
                {"id": "lip_overhang", "what": "The lip overhangs", "what_cut": false,
                 "answer": "not_declared", "ref": null, "why": null, "why_cut": false}
            ]
        }))
    }

    /// The use table: a row per characteristic, most open first, in plain words, with the
    /// model's words quoted on one line; then the caveats, then the assumptions with their
    /// why; counts for the native confirmation. No row says the part fits or holds.
    #[test]
    fn the_use_table_puts_open_rows_first_and_quotes_the_models_words() {
        let table = use_table(&contract_brief(), &[], &[]).unwrap();
        let ids: Vec<&str> = table.rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, ["walls", "thick", "grips", "flat", "comes_out"]);
        let lines: Vec<&str> = table.rows.iter().map(|row| row.line.as_str()).collect();
        assert_eq!(
            lines,
            [
                "\"Walls thick enough\": not declared in the model; the case card asks for it; \
                 next: declare it, proven by a wall_min requirement",
                "\"Lip is 1.2 mm\" (feature \"lip\"): to measure; by measuring lip; next: \
                 measure Lip",
                "\"The lip keeps the 'phone' in\" (feature \"lip\"): checked on the model, rests \
                 on a guess; by the check of requirement grip, the hold; next: measure Lip",
                "\"Lies flat\" (feature \"back\"): not checkable by Hotend; Hotend cannot check \
                 it: \"nothing tests it\"",
                "\"The phone comes out by hand\" (feature \"lip\"): checked on the model; by the \
                 check of requirement grip, the way out",
            ]
        );
        assert_eq!(
            table.caveats,
            [
                "\"The lip overhangs\": not answered in the model",
                "\"A stiff lip cracks\": handled by \"The phone comes out by hand\"",
            ]
        );
        assert_eq!(
            table.assumptions,
            [
                "\"PLA softens in heat\": assumed, because \"meant for indoor use; pick 'PETG' for \
              a car\""
            ]
        );
        assert_eq!(
            (table.characteristics, table.open, table.assumed),
            (5, 4, 1)
        );
        assert_eq!(
            table.count_line(),
            "5 characteristics, 4 open, 1 assumption"
        );
        for line in table.lines() {
            assert!(!line.contains('\n'));
            assert!(!line.contains(" will ") && !line.contains("fits"), "{line}");
        }
        assert_eq!(table.lines()[0], format!("{USE_TABLE_HEADING}:"));
        assert_eq!(table.lines().last().unwrap(), USE_TABLE_LIMITS);
        // The older form has no table: its use line stays alone.
        assert_eq!(use_table(&all_needs(), &[], &[]), None);
    }

    /// A person's own report of a print that proves the guess a row rests on: the row says
    /// that print agrees, goes after the checked rows and is no longer open.
    #[test]
    fn a_row_a_print_proves_says_so_and_is_not_open() {
        let proven: Vec<ProvenGuess> = serde_json::from_value(json!([
            {"guess": {"label": "Lip", "value": 1.2, "unit": "mm", "requirement": "grip",
                       "name": "lip"},
             "day": "2026-12-01", "test_piece": null, "delivery": "export_to_folder",
             "version": 2}
        ]))
        .unwrap();
        let table = use_table(&contract_brief(), &proven, &[]).unwrap();
        let states: Vec<&str> = table.rows.iter().map(|row| row.state.as_str()).collect();
        assert_eq!(
            states,
            [
                "not_declared",
                "cannot_check",
                "checked",
                "proven_by_print",
                "proven_by_print"
            ]
        );
        let last = table.rows.iter().find(|row| row.id == "grips").unwrap();
        assert_eq!(last.state, "proven_by_print");
        assert!(!last.open);
        assert!(
            last.line
                .contains(": your print of 2026-12-01 agrees; by the check")
        );
        assert!(!last.line.contains("next:"));
        let thick = table.rows.iter().find(|row| row.id == "thick").unwrap();
        assert_eq!(thick.state, "proven_by_print");
        assert_eq!(table.open, 2);
        assert_eq!(
            table.count_line(),
            "5 characteristics, 2 open, 1 assumption"
        );
    }

    #[test]
    fn one_proven_dimension_does_not_close_a_multi_size_fit() {
        let mut result = result_with(vec![]);
        result.questions = Some(serde_json::from_value(json!([
            {"requirement":"grip", "text":"Check width and depth", "guessed_params":["lip","depth"]}
        ])).unwrap());
        let mut brief = contract_brief();
        brief.needs = serde_json::from_value(json!([
            {"need":"grips","state":"met_on_guess","by":"contract:grip"}
        ]))
        .unwrap();
        result.use_brief = Some(Box::new(brief.clone()));
        let mut proven: Vec<ProvenGuess> = serde_json::from_value(json!([
            {"guess":{"name":"lip","label":"Lip","value":1.2,"unit":"mm","requirement":"grip"},
             "version":2,"day":"2026-12-01","delivery":"export_to_folder"},
            {"guess":{"name":"depth","label":"Depth","value":2,"unit":"mm","requirement":"grip"},
             "version":2,"day":"2026-12-01","delivery":"export_to_folder"}
        ]))
        .unwrap();
        let check = |entries: &[ProvenGuess], agrees: bool| {
            let evidence = use_proofs(&result, entries);
            let table = use_table(&brief, &evidence, &[]).unwrap();
            let grip = table.rows.iter().find(|row| row.id == "grips").unwrap();
            assert_eq!(grip.open, !agrees);
            assert_eq!(grip.state == "proven_by_print", agrees);
            let lip = table.rows.iter().find(|row| row.id == "thick").unwrap();
            assert_eq!(lip.state, "proven_by_print");
            assert_eq!(
                review_of(&result, entries).0.unwrap().contains("agrees"),
                agrees
            );
        };
        check(&proven[..1], false);
        assert_eq!(proven[0].guess.requirement.as_deref(), Some("grip"));
        check(&proven, true);
        proven[1].test_piece = Some("corner".to_owned());
        check(&proven, false);
        proven[1].test_piece = None;
        proven[1].version = 3;
        check(&proven, false);
        proven[1].version = 2;
        proven[1].day = "2026-12-02".to_owned();
        check(&proven, false);
    }

    /// Long lists are bounded and counted.
    #[test]
    fn the_use_table_is_bounded() {
        let mut brief = contract_brief();
        let row = brief.characteristics[0].clone();
        brief.characteristics = (0..30)
            .map(|index| UseCharacteristic {
                id: format!("c{index}"),
                ..row.clone()
            })
            .collect();
        let caveat = brief.caveats[1].clone();
        brief.caveats = vec![caveat; 30];
        let table = use_table(&brief, &[], &[]).unwrap();
        assert_eq!(table.rows.len(), MAX_TABLE_ROWS);
        assert_eq!((table.rows_more, table.characteristics), (6, 30));
        assert_eq!(table.assumptions.len(), MAX_TABLE_ROWS);
        assert_eq!(table.assumptions.last().unwrap(), "and 7 more");
        assert_eq!(table.assumed, 30);
        assert!(table.lines().contains(&"- and 6 more".to_owned()));
    }
}
