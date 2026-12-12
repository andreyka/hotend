//! "Proven by a print": a guess a person's own report of a print says was right, for later
//! versions of the same project, while what it was printed with stays the same.
//!
//! Guarantees:
//! - A proof comes only from a person's report ([`super::PrintOutcomeRecord`]), of a print
//!   that left Hotend for a real printer (never the simulated one), and only from the newest
//!   report of each print. Reports of another project never count.
//! - A guess counts as proven by a report when the report answers `fits` (on a print reported
//!   `fine` or `with defects`; a failed print proves no fit) about:
//!   - the guess itself: a size by name, label, requirement, unit and value (within 1e-6), a
//!     question by its requirement and the hash of its text; or
//!   - a fit the guess rests on (the guess's own requirement, or a fit that lists its size),
//!     printed exactly as the version has it now: the fit's kind, its fit class and every size
//!     it rests on, each by name and value ([`super::DecisionFit::params_sha256`]), and the
//!     guess's own value with them.
//!     A fit whose class the version does not say (a result from before the engine stated
//!     it) proves nothing through its own row, and reopens nothing, on either side.
//!
//!   And the report's printer, material and nozzle are the version's (for a size, its
//!   calibration table's hash too).
//! - The newest report that speaks about a guess decides: `too_tight` or `too_loose` (on any
//!   print, failed or not) reopens it, about the guess itself or about a fit it rests on.
//!   Nothing is ever deleted; going back to an older version shows what its own key gives.
//! - A proven guess leaves the list of guesses everywhere the list is shown, and is shown
//!   apart, in fixed words that say it rests on the person's own report, the day and whether
//!   it was a test piece or the whole part ([`ProvenGuess::line_with`]). It never says that
//!   something will fit or will print, and nothing here stops or allows a print.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{Decision, DecisionFit, DecisionGuess, PrintOutcomeRecord, fits_of};
use crate::engine::EngineResult;
use crate::guesses::{self, Guess};

/// The label of the line of a proven guess.
pub const PROVEN_LABEL: &str = "Proven by a print";
/// How close a value must be to the one printed.
const SAME_VALUE: f64 = 1e-6;

/// What a version's guesses are proven for: its printer, material and calibration table
/// (what it was built for) and the nozzle the settings name.
#[derive(Debug, Clone, PartialEq)]
pub struct ProofContext {
    pub printer_id: String,
    pub material_id: String,
    pub nozzle_mm: f64,
    pub calibration_sha256: Option<String>,
}

/// A guess a person's report of a print proves, with that report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProvenGuess {
    pub guess: Guess,
    /// The day of the report, `YYYY-MM-DD`, in this computer's time zone (UTC when it cannot be
    /// read).
    pub day: String,
    /// The test piece the print was; `None` for the whole part.
    #[serde(default)]
    pub test_piece: Option<String>,
    /// How the print left Hotend: `bambu_connect` or `export_to_folder`.
    pub delivery: String,
    /// The version that was printed.
    pub version: u32,
}

impl ProvenGuess {
    /// "Proven by a print: Camera width 60 mm (your own report of the whole part,
    /// 2026-12-01)", with every piece of outside text passed through `clean` (the text, the
    /// most characters).
    pub fn line_with(&self, clean: impl Fn(&str, usize) -> String) -> (&'static str, String) {
        let what = self.guess.words().map_or_else(
            || clean(&self.guess.label, guesses::QUESTION_CHARS),
            |_| {
                let label = clean(&self.guess.label, guesses::LABEL_CHARS);
                Guess {
                    label,
                    ..self.guess.clone()
                }
                .words()
                .unwrap_or_default()
            },
        );
        let piece = if self.test_piece.is_some() {
            "a test piece"
        } else {
            "the whole part"
        };
        (
            PROVEN_LABEL,
            format!(
                "{what} (your own report of {piece}, {})",
                clean(&self.day, 10)
            ),
        )
    }
}

/// The lines of proven guesses as "<label>: <text>", at most [`guesses::GUESS_LINES`], then
/// one line that counts the rest: the CLI's and the tests' form of what the confirmation and
/// the Print review show.
pub fn proven_lines(proven: &[ProvenGuess]) -> Vec<String> {
    let mut lines: Vec<String> = proven
        .iter()
        .take(guesses::GUESS_LINES)
        .map(|entry| entry.line_with(crate::research::plain))
        .map(|(label, text)| format!("{label}: {text}"))
        .collect();
    if proven.len() > guesses::GUESS_LINES {
        lines.push(format!(
            "{PROVEN_LABEL}: and {} more",
            proven.len() - guesses::GUESS_LINES
        ));
    }
    lines
}

/// The reports of one project that can prove or reopen a guess: the newest report of each
/// print that went to a real printer, newest first, each with its print's decision.
#[derive(Debug, Clone, Default)]
pub struct Proofs {
    reports: Vec<(PrintOutcomeRecord, Decision)>,
}

impl Proofs {
    /// From reports with their prints' decisions, in any order: the newest report of each
    /// print is kept, a simulated one never.
    pub fn new(mut reports: Vec<(PrintOutcomeRecord, Decision)>) -> Self {
        reports.sort_by(|(a, _), (b, _)| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| b.id.cmp(&a.id))
        });
        let mut seen = BTreeSet::new();
        reports.retain(|(report, _)| seen.insert(report.job_id.clone()));
        reports.retain(|(report, _)| !report.simulated);
        Self { reports }
    }
}

/// What a person's own report of a print says about a characteristic of a version: it did
/// it (`yes`) or it did not (`no`), the day of the report and the version printed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintedRow {
    pub id: String,
    pub answer: String,
    pub day: String,
    pub version: u32,
}

/// What the newest report that answers each characteristic of `result` says, by the same
/// strict sameness as a proven guess: a print that came out (fine or with defects, never a
/// simulated one), of the printer, material and nozzle the version was built for and the
/// settings name now (`context`), with the calibration table too for a row proven by
/// measuring, of a version of the same shape (`same_shape`: the same code and parameters),
/// and an answer about the same characteristic with the same words. The print is the ground
/// truth: its answer stands whatever the row's state on the model.
pub fn printed_with(
    result: &EngineResult,
    proofs: &Proofs,
    context: Option<&ProofContext>,
    same_shape: &dyn Fn(u32) -> bool,
) -> Vec<PrintedRow> {
    let (Some(brief), Some(context)) = (result.use_brief.as_deref(), context) else {
        return Vec::new();
    };
    let mut printed = Vec::new();
    for row in &brief.characteristics {
        let reference = format!(
            "{}{}",
            super::USE_PREFIX,
            crate::research::plain(&row.id, 32)
        );
        let what = super::hash16(&row.what);
        let sized = row
            .proof
            .as_ref()
            .is_some_and(|proof| proof.kind == "measure");
        let said = proofs.reports.iter().find_map(|(report, _)| {
            let counts = matches!(report.outcome.as_str(), "fine" | "defects")
                && report.printer_id == context.printer_id
                && report.material_id == context.material_id
                && same(report.nozzle_mm, context.nozzle_mm)
                && (!sized || report.calibration_sha256 == context.calibration_sha256)
                && same_shape(report.version);
            if !counts {
                return None;
            }
            report
                .rows
                .iter()
                .find(|answer| {
                    answer.reference == reference
                        && matches!(answer.answer.as_str(), "yes" | "no")
                        && answer
                            .printed
                            .as_ref()
                            .is_some_and(|facts| facts.what_sha256 == what)
                })
                .map(|answer| PrintedRow {
                    id: row.id.clone(),
                    answer: answer.answer.clone(),
                    day: day_of(report.created_at_ms),
                    version: report.version,
                })
        });
        printed.extend(said);
    }
    printed
}

/// What the newest report that speaks about a guess says.
enum Said<'a> {
    Proven(&'a PrintOutcomeRecord),
    Reopened,
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= SAME_VALUE
}

/// What `report` (with its print's `decision`) says about `guess` of a version whose fits
/// are `fits`, under `context`; `None` when it says nothing about it.
fn said_by<'a>(
    report: &'a PrintOutcomeRecord,
    decision: &Decision,
    guess: &Guess,
    fits: &[DecisionFit],
    context: &ProofContext,
) -> Option<Said<'a>> {
    let sized = guess.value.zip(guess.name.as_deref());
    if report.printer_id != context.printer_id
        || report.material_id != context.material_id
        || !same(report.nozzle_mm, context.nozzle_mm)
        || (sized.is_some() && report.calibration_sha256 != context.calibration_sha256)
    {
        return None;
    }
    let proves = matches!(report.outcome.as_str(), "fine" | "defects");
    let mut said = None;
    for row in &report.rows {
        let verdict = match row.answer.as_str() {
            "fits" if proves => Said::Proven(report),
            "too_tight" | "too_loose" => Said::Reopened,
            _ => continue,
        };
        let about = if let Some(requirement) = row.reference.strip_prefix("fit:") {
            fit_covers(decision, requirement, guess, fits)
        } else {
            decision.guesses.iter().any(|entry| {
                entry.reference() == row.reference
                    && match (entry, sized) {
                        (
                            DecisionGuess::Size {
                                name,
                                value,
                                label,
                                unit,
                                requirement,
                            },
                            Some((now, named)),
                        ) => {
                            name == named
                                && same(*value, now)
                                && *unit == guess.unit
                                && *requirement == guess.requirement
                                && *label == guess.label
                        }
                        (
                            DecisionGuess::Question {
                                requirement,
                                text_sha256,
                                ..
                            },
                            None,
                        ) => {
                            Some(requirement.as_str()) == guess.requirement.as_deref()
                                && *text_sha256 == super::hash16(&guess.label)
                        }
                        _ => false,
                    }
            })
        };
        if !about {
            continue;
        }
        // A reopening row of the report outweighs a proving one.
        match verdict {
            Said::Reopened => return Some(Said::Reopened),
            proven => said = Some(proven),
        }
    }
    said
}

/// Whether the fit `requirement` of a print's `decision` covers `guess` of a version whose
/// fits are `fits`: the guess rests on it, and it was printed exactly as the version has it.
fn fit_covers(decision: &Decision, requirement: &str, guess: &Guess, fits: &[DecisionFit]) -> bool {
    let Some(printed) = decision
        .fits
        .iter()
        .find(|fit| fit.requirement == requirement)
    else {
        return false;
    };
    let Some(now) = fits.iter().find(|fit| fit.requirement == requirement) else {
        return false;
    };
    // A fit whose class is not known, on either side, proves and reopens nothing.
    if printed.class_unknown || now.class_unknown {
        return false;
    }
    if printed.kind != now.kind || printed.params_sha256 != now.params_sha256 {
        return false;
    }
    let rests = guess.requirement.as_deref() == Some(requirement);
    match guess.value.zip(guess.name.as_deref()) {
        Some((value, name)) => {
            // The size's value then: from the fit, else from the guesses shown.
            let then = printed
                .params
                .iter()
                .find(|param| param.name == name && param.unit == guess.unit)
                .map(|param| param.value)
                .or_else(|| {
                    decision.guesses.iter().find_map(|entry| match entry {
                        DecisionGuess::Size {
                            name: shown,
                            value,
                            unit,
                            ..
                        } if shown == name && *unit == guess.unit => Some(*value),
                        _ => None,
                    })
                });
            let listed = now.params.iter().any(|param| param.name == name);
            (rests || listed) && then.is_some_and(|then| same(then, value))
        }
        None => rests,
    }
}

/// The day of a report, `YYYY-MM-DD`, as a person reads it: in this computer's time zone, as the
/// window shows days, or in UTC when the time zone cannot be read.
pub(crate) fn day_of(created_at_ms: i64) -> String {
    let zone = jiff::tz::TimeZone::try_system().unwrap_or(jiff::tz::TimeZone::UTC);
    day_in(created_at_ms, &zone)
}

/// The day of a report made at `created_at_ms`, as a person reads it (see `day_of`).
pub fn report_day(created_at_ms: i64) -> String {
    day_of(created_at_ms)
}

/// The day of `at_ms` in `zone`, `YYYY-MM-DD`; empty for a time out of range.
fn day_in(at_ms: i64, zone: &jiff::tz::TimeZone) -> String {
    jiff::Timestamp::from_millisecond(at_ms)
        .map(|at| zone.to_datetime(at).strftime("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// The guesses of `result` ([`guesses::guesses`]) without those `proofs` prove under
/// `context`, and those apart, each with the report it rests on. Without a context (a
/// version that does not say what it was built for) nothing is proven.
pub fn guesses_with(
    result: &EngineResult,
    proofs: &Proofs,
    context: Option<&ProofContext>,
) -> (Vec<Guess>, Vec<ProvenGuess>) {
    let all = guesses::guesses(result);
    let Some(context) = context else {
        return (all, Vec::new());
    };
    let fits = fits_of(result);
    let mut open = Vec::new();
    let mut proven = Vec::new();
    for guess in all {
        let said = proofs
            .reports
            .iter()
            .find_map(|(report, decision)| said_by(report, decision, &guess, &fits, context));
        match said {
            Some(Said::Proven(report)) => proven.push(ProvenGuess {
                guess,
                day: day_of(report.created_at_ms),
                test_piece: report.test_piece.clone(),
                delivery: report.delivery.clone(),
                version: report.version,
            }),
            _ => open.push(guess),
        }
    }
    (open, proven)
}

/// Whether `proven` holds `guess`: a guessed size by its name, a question by its requirement.
/// The window's `proof.ts` filters by the same key; the shared fixture pins both.
pub fn is_proven(guess: &Guess, proven: &[ProvenGuess]) -> bool {
    proven
        .iter()
        .any(|entry| match (&guess.name, &entry.guess.name) {
            (Some(name), Some(other)) => name == other,
            (None, None) => {
                guess.requirement.is_some() && guess.requirement == entry.guess.requirement
            }
            _ => false,
        })
}

/// `guesses` without the entries `proven` holds ([`is_proven`]).
pub fn without_proven(guesses: Vec<Guess>, proven: &[ProvenGuess]) -> Vec<Guess> {
    guesses
        .into_iter()
        .filter(|guess| !is_proven(guess, proven))
        .collect()
}

/// The engine's questions of `result` that a proof answers in full: every guessed size the
/// question lists is proven, or (with none) its own entry is. For the assistant's list of
/// questions, which says so instead of asking them.
pub fn proven_questions(result: &EngineResult, proven: &[ProvenGuess]) -> BTreeSet<String> {
    let names: BTreeSet<&str> = proven
        .iter()
        .filter_map(|entry| entry.guess.name.as_deref())
        .collect();
    let asked: BTreeSet<&str> = proven
        .iter()
        .filter(|entry| entry.guess.name.is_none())
        .filter_map(|entry| entry.guess.requirement.as_deref())
        .collect();
    let guessed = |name: &str| {
        result
            .param_specs
            .get(name)
            .is_some_and(|spec| spec.provenance == "guessed")
    };
    result
        .questions
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|question| {
            let sized: Vec<&str> = question
                .guessed_params
                .iter()
                .map(String::as_str)
                .filter(|name| guessed(name))
                .collect();
            if sized.is_empty() {
                asked.contains(question.requirement.as_str())
            } else {
                sized.iter().all(|name| names.contains(name))
            }
        })
        .map(|question| question.requirement.clone())
        .collect()
}

/// A guessed size a fit reported too tight or too loose rests on: one measure row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FollowupSize {
    pub name: String,
    pub label: String,
    /// The value it was printed with.
    pub value: f64,
    pub unit: String,
    /// What the person measured on the print, when the report says.
    #[serde(default)]
    pub measured: Option<f64>,
}

/// What follows a fit reported too tight or too loose, with no AI: the guessed sizes it
/// rests on, each to measure, and the test piece whose region tries it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FitFollowup {
    pub requirement: String,
    pub label: String,
    /// `too_tight` or `too_loose`.
    pub answer: String,
    /// The fit's sizes that were guesses the person was shown, in the fit's order.
    pub sizes: Vec<FollowupSize>,
    /// The first test piece of the printed version whose region tries the fit or one of those
    /// sizes; `None` when none does.
    #[serde(default)]
    pub test_piece: Option<crate::modeling::TestPieceRef>,
}

/// The follow-ups of a report: one per fit it says is too tight or too loose. The sizes are
/// exactly the fit's sizes among the decision's guessed sizes, with the report's measured
/// values; the test piece is one whose `tests` name the fit or one of those sizes, never
/// another region.
pub fn followups(
    report: &PrintOutcomeRecord,
    decision: &Decision,
    result: Option<&EngineResult>,
) -> Vec<FitFollowup> {
    let mut out = Vec::new();
    for row in &report.rows {
        if !matches!(row.answer.as_str(), "too_tight" | "too_loose") {
            continue;
        }
        let Some(requirement) = row.reference.strip_prefix("fit:") else {
            continue;
        };
        let Some(fit) = decision
            .fits
            .iter()
            .find(|fit| fit.requirement == requirement)
        else {
            continue;
        };
        let sizes: Vec<FollowupSize> = fit
            .params
            .iter()
            .filter_map(|param| {
                decision.guesses.iter().find_map(|entry| match entry {
                    DecisionGuess::Size {
                        name,
                        label,
                        value,
                        unit,
                        ..
                    } if *name == param.name => Some(FollowupSize {
                        name: name.clone(),
                        label: label.clone(),
                        value: *value,
                        unit: unit.clone(),
                        measured: report
                            .rows
                            .iter()
                            .find(|answer| answer.reference == entry.reference())
                            .and_then(|answer| answer.measured),
                    }),
                    _ => None,
                })
            })
            .collect();
        let tried: BTreeSet<&str> = std::iter::once(requirement)
            .chain(sizes.iter().map(|size| size.name.as_str()))
            .collect();
        let test_piece = result.and_then(|result| {
            result
                .test_pieces
                .iter()
                .find(|piece| {
                    piece.ok && piece.tests.iter().any(|name| tried.contains(name.as_str()))
                })
                .map(crate::modeling::test_pieces::piece_ref)
        });
        out.push(FitFollowup {
            requirement: requirement.to_owned(),
            label: fit.label.clone(),
            answer: row.answer.clone(),
            sizes,
            test_piece,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use jiff::tz::{TimeZone, offset};

    fn at(text: &str) -> i64 {
        text.parse::<jiff::Timestamp>().unwrap().as_millisecond()
    }

    /// A report's day is the day in the given time zone: late on 1 December in UTC is already
    /// 2 December two hours east, and early on 2 December in UTC is still 1 December eight
    /// hours west.
    #[test]
    fn a_reports_day_is_the_day_in_the_time_zone() {
        let late = at("2026-12-01T23:30:00Z");
        assert_eq!(day_in(late, &TimeZone::UTC), "2026-12-01");
        assert_eq!(day_in(late, &TimeZone::fixed(offset(2))), "2026-12-02");
        let early = at("2026-12-02T03:00:00Z");
        assert_eq!(day_in(early, &TimeZone::fixed(offset(-8))), "2026-12-01");
        assert_eq!(day_in(early, &TimeZone::UTC), "2026-12-02");
        assert_eq!(day_of(late).len(), 10);
    }
}
