//! What a print job was decided with, and how a print came out, as the person reported it.
//!
//! Guarantees:
//! - The decision of a job ([`Decision`]) is made when the job is confirmed and written once
//!   (`Store::set_print_decision`): the guesses the person was shown, every fit the version
//!   declares (with its kind, its fit class and every size it rests on: name, value, unit and
//!   whether it was a guess then), and the sticking settings of the plan the file was sliced
//!   with, while that plan was still the plate's plan. A job with no stored decision (confirmed
//!   before decisions were kept, or whose write failed) gets one recomputed from the version's
//!   result, without sticking settings: it is treated like an older job.
//! - A decision is bounded: at most [`MAX_DECISION_ENTRIES`] guesses and fits together (fits
//!   first, at most [`MAX_DECISION_FITS`]), at most [`MAX_FIT_PARAMS`] sizes listed per fit,
//!   and at most [`MAX_DECISION_JSON`] bytes. A fit's hash ([`DecisionFit::params_sha256`])
//!   is over all of its sizes, listed or not. Labels are one plain line, cut as the guesses
//!   are cut.
//! - Within one decision every reference (`fit:`, `size:`, `question:`) is held once, the first
//!   entry kept, and a question with no requirement is left out.
//! - A report ([`PrintOutcomeInput`]) is taken only for a job whose file left Hotend:
//!   `exported`, `handed_off` and `finished`, and `failed` or `cancelled` after it had been
//!   claimed for a delivery. A job of the simulated printer takes one too, marked
//!   `simulated`. Everything else is refused, and so is a report that names a defect outside
//!   [`DEFECTS`], a defect with `fine` or `not_printed`, no defect with `defects`, rows with
//!   `not_printed`, an entry the decision does not hold, an answer outside [`ANSWERS`], a
//!   measured value on anything but a guessed size or one that is not a number above 0 and at
//!   most [`MAX_MEASURED`], and a fifth report. Each refusal names its field first.
//! - The person's words are kept as one plain line of at most [`MAX_WORDS`] characters with
//!   double quotes turned into single ones; they are data, never part of a sentence of
//!   Hotend's.
//! - Nothing here can start, change or stop a print, and nothing here is a tool of the
//!   assistant.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::EngineResult;
use crate::guesses::{self, Guess};
use crate::paths::DataDir;
use crate::printing::PrintJob;
use crate::store::{
    MAX_OUTCOMES_PER_JOB, NewPrintOutcome, OutcomeAnswer, PendingPrintJob, PrintOutcomeRecord,
    PrintedFacts, SliceRecord, Store, StoreError,
};
use crate::util::sha256_hex;

pub(crate) mod history;
mod results;
pub use results::{
    MAX_RESULT_LINES, MAX_RESULTS_BYTES, RESULTS_CUT, RESULTS_HEADER, results_block,
};
mod fixes;
pub use fixes::{
    AnsweredReport, FIX_ASK, FIX_AUDIT_KIND, FIX_AUDIT_NAME, FIX_HEADER, FIX_MEASURE_FIRST,
    FIX_NOT_STARTED_NAME, FixError, FixRequest, answered_by, checked_fix, fix_of, measure_first,
    wants_fix,
};
mod proofs;
pub use history::{ADHESION_DEFECTS, MAX_HISTORY_LEVEL, PrintHistory, floor_of, history_of};
pub use proofs::{
    FitFollowup, FollowupSize, PROVEN_LABEL, PrintedRow, ProofContext, Proofs, ProvenGuess,
    guesses_with, is_proven, printed_with, proven_lines, proven_questions, report_day,
    without_proven,
};

/// The layout version of a stored [`Decision`].
pub const DECISION_SCHEMA: u32 = 1;
/// The most guesses and fits a decision holds together.
pub const MAX_DECISION_ENTRIES: usize = 24;
/// The most fits a decision holds.
pub const MAX_DECISION_FITS: usize = 12;
/// The most sizes listed per fit.
pub const MAX_FIT_PARAMS: usize = 12;
/// The largest decision, in bytes of JSON.
pub const MAX_DECISION_JSON: usize = 8 * 1024;
/// The longest line of the person's own words, in characters.
pub const MAX_WORDS: usize = 200;
/// The largest measured value a report takes.
pub const MAX_MEASURED: f64 = 10_000.0;

/// How a print came out: printed fine, printed with defects, failed during the print, not
/// printed.
pub const OUTCOMES: [&str; 4] = ["fine", "defects", "failed", "not_printed"];
/// The answers about a fit or a guess.
pub const ANSWERS: [&str; 4] = ["fits", "too_tight", "too_loose", "not_tried"];
/// The answers about a characteristic of the printed version: it did it, it did not, or it
/// was not tried.
pub const USE_ANSWERS: [&str; 3] = ["yes", "no", "not_tried"];
/// How a report's row names a characteristic: `use:<id>`.
pub const USE_PREFIX: &str = "use:";
/// The longest question the report form asks about a characteristic.
pub const USE_QUESTION_CHARS: usize = 200;

/// The class of the one change a defect asks for.
pub const CLASS_MODEL: &str = "model";
pub const CLASS_ORIENTATION: &str = "orientation_and_supports";
pub const CLASS_SETTINGS: &str = "settings";
pub const CLASS_NONE: &str = "none";

/// A defect of the closed list: its id, its words, and the class of the change it asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Defect {
    pub id: &'static str,
    pub label: &'static str,
    pub class: &'static str,
}

/// The defects a report can name, and no others.
pub const DEFECTS: [Defect; 11] = [
    Defect {
        id: "did_not_stick",
        label: "did not stick",
        class: CLASS_SETTINGS,
    },
    Defect {
        id: "lifted",
        label: "a corner or edge lifted off the plate (warping)",
        class: CLASS_SETTINGS,
    },
    Defect {
        id: "stringing",
        label: "stringing",
        class: CLASS_SETTINGS,
    },
    Defect {
        id: "supports",
        label: "supports failed or hard to remove",
        class: CLASS_ORIENTATION,
    },
    Defect {
        id: "layer_shift",
        label: "layer shift",
        class: CLASS_SETTINGS,
    },
    Defect {
        id: "rough_overhang",
        label: "rough overhang",
        class: CLASS_ORIENTATION,
    },
    Defect {
        id: "wrong_size",
        label: "wrong size",
        class: CLASS_MODEL,
    },
    Defect {
        id: "elephant_foot",
        label: "the bottom edge flares out",
        class: CLASS_SETTINGS,
    },
    Defect {
        id: "layers_split",
        label: "layers separated, or the part broke along its layers",
        class: CLASS_SETTINGS,
    },
    Defect {
        id: "gaps",
        label: "thin or missing lines",
        class: CLASS_SETTINGS,
    },
    Defect {
        id: "other",
        label: "other",
        class: CLASS_NONE,
    },
];

/// The defect with this id.
pub fn defect(id: &str) -> Option<&'static Defect> {
    DEFECTS.iter().find(|defect| defect.id == id)
}

/// What a print job was decided with (`pending_print_jobs.decision_json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub schema: u32,
    /// The test piece the job printed; `None` for the whole part.
    #[serde(default)]
    pub test_piece: Option<String>,
    /// The guesses the person was shown, in the order shown.
    #[serde(default)]
    pub guesses: Vec<DecisionGuess>,
    /// The fits of the version (only those the test piece tries, for a test piece).
    #[serde(default)]
    pub fits: Vec<DecisionFit>,
    /// The sticking settings of the plan the file was sliced with, by field
    /// (`adhesion.level`, ...); `None` when the plan was blocked, no plate was chosen, the
    /// plan was no longer the plate's plan, or the job is an older one.
    #[serde(default)]
    pub sticking: Option<BTreeMap<String, Value>>,
}

/// A guess as the person was shown it at the decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "key", rename_all = "snake_case")]
pub enum DecisionGuess {
    /// A guessed size.
    Size {
        name: String,
        label: String,
        value: f64,
        unit: String,
        #[serde(default)]
        requirement: Option<String>,
    },
    /// A question with no size behind it, by its requirement and the hash of its text.
    Question {
        requirement: String,
        text_sha256: String,
        label: String,
    },
}

impl DecisionGuess {
    /// `size:<name>` or `question:<requirement>`: how a report's row names it.
    pub fn reference(&self) -> String {
        match self {
            Self::Size { name, .. } => format!("size:{name}"),
            Self::Question { requirement, .. } => format!("question:{requirement}"),
        }
    }
}

/// A fit of the version as it was printed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionFit {
    pub requirement: String,
    /// `fit` or `reference_fit`.
    pub kind: String,
    /// The class the fit was declared with; `None` for a reference fit that names none.
    #[serde(default)]
    pub fit_class: Option<String>,
    /// True when the version does not say which class the fit has (a result from before the
    /// engine stated it): such a fit never proves or reopens a guess through its own row.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub class_unknown: bool,
    pub label: String,
    /// The sizes it rests on, by name (at most [`MAX_FIT_PARAMS`] listed).
    pub params: Vec<FitParam>,
    /// The first 16 hex digits of the SHA-256 over the kind, the fit class and every size's
    /// name, unit and value, sorted by name: a fit printed with other sizes or another class has
    /// another hash.
    pub params_sha256: String,
}

impl DecisionFit {
    /// `fit:<requirement>`: how a report's row names it.
    pub fn reference(&self) -> String {
        format!("fit:{}", self.requirement)
    }
}

/// One size a fit rests on, as it was at the decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FitParam {
    pub name: String,
    pub value: f64,
    pub unit: String,
    /// Whether the size was a guess then.
    pub guessed: bool,
}

/// One row of the report form: a fit or a guess of the decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportRow {
    #[serde(rename = "ref")]
    pub reference: String,
    /// `fit`, `size` or `question`.
    pub kind: String,
    pub label: String,
    /// A guessed size's value, in `unit`; `None` otherwise.
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub unit: String,
}

/// A report a person makes about a print.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrintOutcomeInput {
    /// One of [`OUTCOMES`].
    pub outcome: String,
    /// Ids of [`DEFECTS`].
    #[serde(default)]
    pub defects: Vec<String>,
    /// Answers about the decision's fits and guesses; a missing one is `not_tried`.
    #[serde(default)]
    pub rows: Vec<OutcomeAnswer>,
    /// The person's own words, one line.
    #[serde(default)]
    pub words: Option<String>,
}

/// A stored report, as the window and the command line show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrintOutcome {
    pub id: String,
    pub outcome: String,
    pub defects: Vec<String>,
    pub rows: Vec<OutcomeAnswer>,
    pub words: String,
    pub simulated: bool,
    pub test_piece: Option<String>,
    pub created_at_ms: i64,
}

impl From<&PrintOutcomeRecord> for PrintOutcome {
    fn from(record: &PrintOutcomeRecord) -> Self {
        Self {
            id: record.id.clone(),
            outcome: record.outcome.clone(),
            defects: record.defects.clone(),
            rows: record.rows.clone(),
            words: record.words.clone(),
            simulated: record.simulated,
            test_piece: record.test_piece.clone(),
            created_at_ms: record.created_at_ms,
        }
    }
}

/// Why a report was not taken.
#[derive(Debug, thiserror::Error)]
pub enum OutcomeError {
    /// The report, or the job, is not one a report is taken for; the text names the field.
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Whether a job in `status` with `delivery` takes a report: its file left Hotend.
pub fn takes_report(status: &str, delivery: Option<&str>) -> bool {
    match status {
        "exported" | "handed_off" | "finished" => true,
        // Claimed for a delivery first (the claim records it; a job withdrawn while pending
        // has none).
        "failed" | "cancelled" => delivery.is_some(),
        _ => false,
    }
}

fn hash16(text: &str) -> String {
    sha256_hex(text.as_bytes())[..16].to_owned()
}

/// The hash of a fit as printed: its kind, its class and every size's name, unit and value.
pub fn fit_hash(kind: &str, fit_class: Option<&str>, params: &[FitParam]) -> String {
    let mut sorted: Vec<&FitParam> = params.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut text = format!("{kind}\n{}\n", fit_class.unwrap_or(""));
    for param in sorted {
        text.push_str(&format!(
            "{}={:.6} {}\n",
            param.name, param.value, param.unit
        ));
    }
    hash16(&text)
}

/// The fits a version declares (contract requirements of kind `fit` or `reference_fit`),
/// in the contract's order, each with every size it rests on.
pub fn fits_of(result: &EngineResult) -> Vec<DecisionFit> {
    let mut fits = Vec::new();
    for check in result.checks.iter().filter(|check| check.id == "contract") {
        let data = &check.data;
        let kind = data["requirement_kind"].as_str().unwrap_or_default();
        if kind != "fit" && kind != "reference_fit" {
            continue;
        }
        let Some(requirement) = data["requirement"].as_str().filter(|id| !id.is_empty()) else {
            continue;
        };
        let requirement = crate::research::plain(requirement, 64);
        // A stated class (null included) is what the version says; a row without the key is
        // from before the engine stated it.
        let stated = data.get("fit_class").is_some();
        let fit_class = data["fit_class"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| {
                if stated {
                    return None;
                }
                // A version built before the engine stated the class: the pockets' classes.
                let classes: BTreeSet<&str> = data["pockets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|pocket| pocket["fit_class"].as_str())
                    .collect();
                (!classes.is_empty()).then(|| classes.into_iter().collect::<Vec<_>>().join("+"))
            })
            .map(|class| crate::research::plain(&class, 32));
        // Unknown: no key, and for a reference fit no pocket that names one either.
        let class_unknown = !stated && fit_class.is_none();
        let mut params: Vec<FitParam> = data["params"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|name| {
                let spec = result.param_specs.get(name)?;
                Some(FitParam {
                    name: crate::research::plain(name, 64),
                    value: result.params.get(name).copied().unwrap_or(spec.default),
                    unit: crate::research::plain(&spec.unit, 8),
                    guessed: spec.provenance == "guessed",
                })
            })
            .collect();
        params.sort_by(|a, b| a.name.cmp(&b.name));
        params.dedup_by(|a, b| a.name == b.name);
        let sizes = fit_hash(kind, fit_class.as_deref(), &params);
        let params_sha256 = match data["target_sha256"].as_str() {
            Some(target) => hash16(&format!("{target}\n{sizes}")),
            None => sizes,
        };
        params.truncate(MAX_FIT_PARAMS);
        let words = guesses::readable(&requirement.replace('_', " "));
        let label = match fit_class.as_deref() {
            // A holding fit's report row is its grip ("Grip: ... (hold fit)"): the label is
            // not part of the hash.
            Some("hold") => format!("Grip: {words} (hold fit)"),
            Some(class) => format!("{words} ({class} fit)"),
            None => words,
        };
        fits.push(DecisionFit {
            requirement,
            kind: kind.to_owned(),
            fit_class,
            class_unknown,
            label: crate::research::plain(&label, guesses::LABEL_CHARS),
            params,
            params_sha256,
        });
    }
    fits
}

/// A guess of the list as the decision keeps it.
fn decision_guess(guess: &Guess) -> DecisionGuess {
    match (guess.name.as_deref(), guess.value) {
        (Some(name), Some(value)) => DecisionGuess::Size {
            name: name.to_owned(),
            label: guess.label.clone(),
            value,
            unit: guess.unit.clone(),
            requirement: guess.requirement.clone(),
        },
        _ => DecisionGuess::Question {
            requirement: guess.requirement.clone().unwrap_or_default(),
            text_sha256: hash16(&guess.label),
            label: guess.label.clone(),
        },
    }
}

/// The decision of a job of `result`: of the whole part, or of the test piece `test_piece`
/// (whose region tries the names in its `tests`), with the guesses `shown` the person saw and
/// the plan's `sticking` settings.
pub fn decision_of(
    result: &EngineResult,
    test_piece: Option<&str>,
    shown: &[Guess],
    sticking: Option<BTreeMap<String, Value>>,
) -> Decision {
    let mut fits = fits_of(result);
    let mut entries: Vec<DecisionGuess> = shown.iter().map(decision_guess).collect();
    // One entry per reference, the first kept; a question with no requirement has none.
    entries.retain(|entry| {
        !matches!(entry, DecisionGuess::Question { requirement, .. } if requirement.is_empty())
    });
    let mut seen = BTreeSet::new();
    fits.retain(|fit| seen.insert(fit.reference()));
    entries.retain(|entry| seen.insert(entry.reference()));
    if let Some(piece) = test_piece {
        let tests: BTreeSet<&str> = result
            .test_pieces
            .iter()
            .find(|candidate| candidate.name == piece)
            .map(|found| found.tests.iter().map(String::as_str).collect())
            .unwrap_or_default();
        fits.retain(|fit| {
            tests.contains(fit.requirement.as_str())
                || fit
                    .params
                    .iter()
                    .any(|param| tests.contains(param.name.as_str()))
        });
        let reached: BTreeSet<String> = fits
            .iter()
            .flat_map(|fit| {
                std::iter::once(fit.requirement.clone())
                    .chain(fit.params.iter().map(|param| param.name.clone()))
            })
            .collect();
        let named = |name: &str| tests.contains(name) || reached.contains(name);
        entries.retain(|entry| match entry {
            DecisionGuess::Size {
                name, requirement, ..
            } => named(name) || requirement.as_deref().is_some_and(named),
            DecisionGuess::Question { requirement, .. } => named(requirement),
        });
    }
    fits.truncate(MAX_DECISION_FITS);
    entries.truncate(MAX_DECISION_ENTRIES - fits.len());
    let mut decision = Decision {
        schema: DECISION_SCHEMA,
        test_piece: test_piece.map(str::to_owned),
        guesses: entries,
        fits,
        sticking,
    };
    while serde_json::to_vec(&decision).map_or(0, |bytes| bytes.len()) > MAX_DECISION_JSON {
        if decision.guesses.pop().is_none() && decision.fits.pop().is_none() {
            break;
        }
    }
    decision
}

/// The test piece a slice record names; `None` for a slice of the whole part.
fn test_piece_of(record: &SliceRecord) -> Option<String> {
    crate::modeling::test_pieces::sliced_piece(&record.job).map(str::to_owned)
}

/// The version's stored engine result.
fn result_of(data: &DataDir, project_id: &str, version: u32) -> Option<EngineResult> {
    const MAX_RESULT_BYTES: u64 = 64 * 1024 * 1024;
    let path = data
        .version_dir(project_id, version)
        .ok()?
        .join("result.json");
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_RESULT_BYTES {
        return None;
    }
    // Lenient: the version's own stored copy, perhaps from a newer build (crate::stored).
    crate::stored::from_slice("a version's result.json", &std::fs::read(&path).ok()?).ok()
}

/// The decision a job keeps from its confirmation, when it has one that reads.
fn stored_decision(store: &Store, job: &PendingPrintJob) -> Result<Option<Decision>, StoreError> {
    Ok(store
        .print_decision(&job.id)?
        .and_then(|stored| serde_json::from_str::<Decision>(&stored).ok()))
}

/// The decision of a job without a stored one, recomputed from its version's `result` (all
/// its guesses, no sticking settings), of the test piece its slice record names.
fn recomputed(
    store: &Store,
    job: &PendingPrintJob,
    result: &EngineResult,
) -> Result<Decision, StoreError> {
    let record = store.slice(&job.project_id, job.version, &job.profile_hash)?;
    let piece = record.as_ref().and_then(test_piece_of);
    Ok(decision_of(
        result,
        piece.as_deref(),
        &guesses::guesses(result),
        None,
    ))
}

/// The decision of a job: the stored one, or for a job without one, the one recomputed from
/// its version's result (all its guesses, no sticking settings). `None` when neither can be
/// read.
pub(crate) fn decision_for(
    store: &Store,
    data: &DataDir,
    job: &PendingPrintJob,
) -> Result<Option<Decision>, StoreError> {
    if let Some(decision) = stored_decision(store, job)? {
        return Ok(Some(decision));
    }
    match result_of(data, &job.project_id, job.version) {
        Some(result) => Ok(Some(recomputed(store, job, &result)?)),
        None => Ok(None),
    }
}

/// The rows of the report form for a decision: its fits, then its guesses.
pub fn report_rows(decision: &Decision) -> Vec<ReportRow> {
    let fits = decision.fits.iter().map(|fit| ReportRow {
        reference: fit.reference(),
        kind: "fit".to_owned(),
        label: fit.label.clone(),
        value: None,
        unit: String::new(),
    });
    let guesses = decision.guesses.iter().map(|guess| match guess {
        DecisionGuess::Size {
            label, value, unit, ..
        } => ReportRow {
            reference: guess.reference(),
            kind: "size".to_owned(),
            label: label.clone(),
            value: Some(*value),
            unit: unit.clone(),
        },
        DecisionGuess::Question { label, .. } => ReportRow {
            reference: guess.reference(),
            kind: "question".to_owned(),
            label: label.clone(),
            value: None,
            unit: String::new(),
        },
    });
    fits.chain(guesses).collect()
}

/// A characteristic of the printed version as the report form asks about it (`use:<id>`,
/// kind `use`, the question as its label), with what it was when it was printed.
#[derive(Debug, Clone, PartialEq)]
pub struct UseRow {
    pub row: ReportRow,
    pub facts: PrintedFacts,
}

/// The question the report asks about a characteristic: its kind card's own question for that
/// row, or a plain one for a row the card does not know (one the assistant added, or a part of
/// kind other).
pub fn use_question(kind: &str, id: &str, what: &str) -> String {
    crate::review::card_question(kind, id)
        .unwrap_or_else(|| format!("Did the part do this: {}?", crate::purpose::quoted(what)))
}

/// The characteristics the report form asks about for a print of `result`: every row of its
/// use contract for the whole part, and for a test piece only the rows proven by printing
/// that piece. None for a version without a use contract.
pub fn use_rows(result: &EngineResult, test_piece: Option<&str>) -> Vec<UseRow> {
    let Some(brief) = result.use_brief.as_deref() else {
        return Vec::new();
    };
    brief
        .characteristics
        .iter()
        .filter(|row| match test_piece {
            None => true,
            Some(piece) => row.proof.as_ref().is_some_and(|proof| {
                proof.kind == "test_piece" && proof.reference.as_deref() == Some(piece)
            }),
        })
        .take(MAX_DECISION_ENTRIES)
        .map(|row| UseRow {
            row: ReportRow {
                reference: format!("{USE_PREFIX}{}", crate::research::plain(&row.id, 32)),
                kind: "use".to_owned(),
                label: crate::research::plain(
                    &use_question(&brief.kind, &row.id, &row.what),
                    USE_QUESTION_CHARS,
                ),
                value: None,
                unit: String::new(),
            },
            facts: PrintedFacts {
                what: row.what.clone(),
                what_sha256: hash16(&row.what),
                state: row.state.clone(),
            },
        })
        .collect()
}

/// The person's words as they are kept: one plain line of at most [`MAX_WORDS`] characters,
/// double quotes turned into single ones.
pub fn kept_words(words: &str) -> String {
    crate::research::plain(words, MAX_WORDS - 1).replace('"', "'")
}

/// A report as it is kept, once every field is checked against the decision.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckedReport {
    pub outcome: String,
    pub defects: Vec<String>,
    pub rows: Vec<OutcomeAnswer>,
    pub words: String,
}

/// Checks a report against the job's decision and the characteristics its form asked about
/// (`uses`). Each refusal names its field first.
pub fn check_report(
    input: &PrintOutcomeInput,
    decision: &Decision,
    uses: &[UseRow],
) -> Result<CheckedReport, String> {
    let outcome = input.outcome.as_str();
    if !OUTCOMES.contains(&outcome) {
        return Err(format!("outcome: must be one of {}", OUTCOMES.join(", ")));
    }
    let mut defects: Vec<String> = Vec::new();
    for id in &input.defects {
        if defect(id).is_none() {
            return Err(format!(
                "defects: an unknown defect; the defects are {}",
                DEFECTS.map(|defect| defect.id).join(", ")
            ));
        }
        if !defects.contains(id) {
            defects.push(id.clone());
        }
    }
    match outcome {
        "defects" if defects.is_empty() => {
            return Err("defects: a print with defects names at least one".to_owned());
        }
        "fine" | "not_printed" if !defects.is_empty() => {
            return Err(format!(
                "defects: a print reported as {} names no defect",
                if outcome == "fine" {
                    "fine"
                } else {
                    "not printed"
                }
            ));
        }
        _ => {}
    }
    if outcome == "not_printed" && !input.rows.is_empty() {
        return Err("rows: a print that was not printed has no answers about fits".to_owned());
    }
    let sizes: BTreeSet<String> = decision
        .guesses
        .iter()
        .filter(|guess| matches!(guess, DecisionGuess::Size { .. }))
        .map(DecisionGuess::reference)
        .collect();
    let known: BTreeSet<String> = decision
        .fits
        .iter()
        .map(DecisionFit::reference)
        .chain(decision.guesses.iter().map(DecisionGuess::reference))
        .chain(uses.iter().map(|used| used.row.reference.clone()))
        .collect();
    let mut rows: Vec<OutcomeAnswer> = Vec::new();
    for row in &input.rows {
        if !known.contains(&row.reference) {
            return Err(
                "rows: an entry this print was not decided with; answer only the rows the \
                 report lists"
                    .to_owned(),
            );
        }
        if rows.iter().any(|seen| seen.reference == row.reference) {
            return Err("rows: an entry is answered twice".to_owned());
        }
        let used = uses.iter().find(|used| used.row.reference == row.reference);
        if used.is_some() {
            if !USE_ANSWERS.contains(&row.answer.as_str()) {
                return Err(format!(
                    "rows: an answer about a characteristic must be one of {}",
                    USE_ANSWERS.join(", ")
                ));
            }
        } else if !ANSWERS.contains(&row.answer.as_str()) {
            return Err(format!(
                "rows: an answer must be one of {}",
                ANSWERS.join(", ")
            ));
        }
        if let Some(measured) = row.measured {
            if !sizes.contains(&row.reference) {
                return Err("rows: a measured value goes only with a guessed size".to_owned());
            }
            if !measured.is_finite() || measured <= 0.0 || measured > MAX_MEASURED {
                return Err(format!(
                    "rows: a measured value is a number above 0 and at most {MAX_MEASURED}"
                ));
            }
        }
        rows.push(OutcomeAnswer {
            printed: used.map(|used| used.facts.clone()),
            ..row.clone()
        });
    }
    Ok(CheckedReport {
        outcome: outcome.to_owned(),
        defects,
        rows,
        words: input.words.as_deref().map(kept_words).unwrap_or_default(),
    })
}

/// What a report copies from its job's slice record: the printer, plate, material, nozzle
/// and test piece.
fn job_facts(
    record: Option<&SliceRecord>,
) -> (String, Option<String>, String, f64, Option<String>) {
    let job = record.map_or(&Value::Null, |record| &record.job);
    let text = |value: &Value| value.as_str().map(|text| crate::research::plain(text, 64));
    let nozzle = job["nozzle_diameter_mm"]
        .as_f64()
        .or_else(|| job["nozzles"][0]["diameter_mm"].as_f64())
        .unwrap_or(0.0);
    (
        text(&job["printer_id"]).unwrap_or_default(),
        text(&job["plate_type"]),
        text(&job["material"]["id"]).unwrap_or_default(),
        nozzle,
        record.and_then(test_piece_of),
    )
}

/// Adds a person's report about the print job `job_id`, checked against the job and its
/// decision. Returns the stored report.
pub(crate) fn record(
    store: &Store,
    data: &DataDir,
    job_id: &str,
    input: &PrintOutcomeInput,
) -> Result<PrintOutcomeRecord, OutcomeError> {
    let job = store.print_job(job_id)?;
    if !takes_report(&job.status, job.delivery.as_deref()) {
        return Err(OutcomeError::Invalid(format!(
            "job: a report is taken only for a print whose file left Hotend (exported, handed \
             off, finished, or failed or cancelled after it was sent); this job is {}",
            job.status.replace('_', " ")
        )));
    }
    if store.print_outcomes_of_job(&job.id)?.len() >= MAX_OUTCOMES_PER_JOB {
        return Err(OutcomeError::Invalid(format!(
            "report: this print already has {MAX_OUTCOMES_PER_JOB} reports, the most one print \
             takes"
        )));
    }
    let decision = decision_for(store, data, &job)?.unwrap_or(Decision {
        schema: DECISION_SCHEMA,
        test_piece: None,
        guesses: Vec::new(),
        fits: Vec::new(),
        sticking: None,
    });
    let record = store.slice(&job.project_id, job.version, &job.profile_hash)?;
    let (printer_id, plate_type, material_id, nozzle_mm, test_piece) = job_facts(record.as_ref());
    // The characteristics the form asked about, as the printed version has them.
    let uses = result_of(data, &job.project_id, job.version)
        .map(|result| use_rows(&result, test_piece.as_deref()))
        .unwrap_or_default();
    let checked = check_report(input, &decision, &uses).map_err(OutcomeError::Invalid)?;
    let calibration_sha256 = data
        .version_dir(&job.project_id, job.version)
        .ok()
        .and_then(|dir| crate::modeling::BuiltFor::read(&dir))
        .and_then(|built| built.calibration_sha256);
    let delivery = job.delivery.clone().unwrap_or_default();
    let new = NewPrintOutcome {
        job_id: job.id.clone(),
        project_id: job.project_id.clone(),
        version: job.version,
        slice_sha256: job.slice_sha256.clone(),
        test_piece,
        printer_id,
        plate_type,
        material_id,
        nozzle_mm,
        calibration_sha256,
        simulated: delivery == "simulated_printer",
        delivery,
        outcome: checked.outcome,
        defects: checked.defects,
        rows: checked.rows,
        words: checked.words,
    };
    Ok(store.insert_print_outcome(&new)?)
}

/// A job as the facade shows it: with its newest report, how many it has and whether it takes
/// one; with `full` also (while it takes one) the rows of the report form, and what follows a
/// fit its newest report says is too tight or too loose. The decision and the version's result
/// are read at most once each, and the result only when it is needed.
pub(crate) fn shown(store: &Store, data: &DataDir, job: PendingPrintJob, full: bool) -> PrintJob {
    let reports = store.print_outcomes_of_job(&job.id).unwrap_or_default();
    let reportable =
        takes_report(&job.status, job.delivery.as_deref()) && reports.len() < MAX_OUTCOMES_PER_JOB;
    let wants_rows = full && reportable;
    // What follows the newest report: the fits it says are too tight or too loose.
    let wants_followups = full
        && reports.first().is_some_and(|newest| {
            newest
                .rows
                .iter()
                .any(|row| matches!(row.answer.as_str(), "too_tight" | "too_loose"))
        });
    let mut report_rows = Vec::new();
    let mut fit_followups = Vec::new();
    if wants_rows || wants_followups {
        let stored = stored_decision(store, &job).ok().flatten();
        let result = (stored.is_none() || wants_followups || wants_rows)
            .then(|| result_of(data, &job.project_id, job.version))
            .flatten();
        let decision = stored.or_else(|| {
            result
                .as_ref()
                .and_then(|result| recomputed(store, &job, result).ok())
        });
        if let Some(decision) = decision {
            if wants_rows {
                report_rows = self::report_rows(&decision);
                if let Some(result) = &result {
                    let uses = use_rows(result, decision.test_piece.as_deref());
                    report_rows.extend(uses.into_iter().map(|used| used.row));
                }
            }
            if let (true, Some(newest)) = (wants_followups, reports.first()) {
                fit_followups = proofs::followups(newest, &decision, result.as_ref());
            }
        }
    }
    // The offer to keep the sticking settings, for a job whose newest report is fine.
    let baseline_offer = (full
        && reports
            .first()
            .is_some_and(|newest| newest.outcome == "fine"))
    .then(|| baseline_offer(store, data, &job.id))
    .flatten();
    // The fix proposal under the newest report, where the Print panel shows the report.
    let fix_request = if full {
        fixes::fix_of(store, &reports)
    } else {
        None
    };
    let mut shown = PrintJob::from(job);
    shown.baseline_offer = baseline_offer;
    shown.fix_request = fix_request;
    shown.outcome = reports.first().map(PrintOutcome::from);
    shown.fit_followups = fit_followups;
    shown.outcomes_count = u32::try_from(reports.len()).unwrap_or(u32::MAX);
    shown.reportable = reportable;
    shown.report_rows = report_rows;
    shown.asks_report = reportable && reports.is_empty() && printer_ended_lately(&shown.detail);
    shown
}

/// How many days after the printer reported a job's end a report of it is asked for.
pub const ASK_REPORT_DAYS: i64 = 14;
/// How many jobs of a project a report is asked for at once, newest first.
pub const ASKED_REPORTS: usize = 3;

/// Whether the printer reported the job's end within [`ASK_REPORT_DAYS`] days.
fn printer_ended_lately(detail: &crate::printing::PrintJobDetail) -> bool {
    let since = crate::util::now_ms() - ASK_REPORT_DAYS * 24 * 60 * 60 * 1000;
    detail
        .printer_end
        .as_ref()
        .is_some_and(|end| end.at_ms >= since)
}

/// The jobs of a list (newest first) as the facade shows them: every job with its newest
/// report, its count and whether it takes one; the rows of the report form and the follow-ups
/// of a too tight or too loose fit only for the jobs the Print panel can show a form for, the
/// newest job and up to [`LISTED_FORMS`] more, the newest jobs of a real printer that take a
/// report and have none.
pub(crate) fn shown_list(
    store: &Store,
    data: &DataDir,
    jobs: Vec<PendingPrintJob>,
) -> Vec<PrintJob> {
    let mut forms = 0;
    let mut asked = 0;
    let mut out = Vec::with_capacity(jobs.len());
    for (index, job) in jobs.into_iter().enumerate() {
        let brief = shown(store, data, job.clone(), false);
        let unreported = brief.reportable
            && brief.outcomes_count == 0
            && job.delivery.as_deref() != Some("simulated_printer");
        let form = index == 0 || (forms < LISTED_FORMS && unreported);
        if form && index > 0 {
            forms += 1;
        }
        let mut shown_job = if form {
            shown(store, data, job, true)
        } else {
            brief
        };
        // A report is asked for the newest few printer ends only.
        if shown_job.asks_report {
            asked += 1;
            shown_job.asks_report = asked <= ASKED_REPORTS;
        }
        out.push(shown_job);
    }
    out
}

/// How many reportable jobs without a report, besides the newest job, a list fills the report
/// form's rows for.
pub const LISTED_FORMS: usize = 3;

/// The words a baseline kept from a print carries as its label.
pub const KEPT_SOURCE: &str = "kept from a print reported good in Hotend";

/// A proven baseline kept from a print, and the one it replaced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BaselineKept {
    pub kept: crate::modeling::ProvenBaseline,
    #[serde(default)]
    pub replaced: Option<crate::modeling::ProvenBaseline>,
}

/// The proven baseline a print job's offer would replace: its day and its label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplacedBaseline {
    pub printed_on: String,
    pub source: String,
}

/// The offer to keep a print's sticking settings as proven: present exactly when
/// [`baseline_of`] would keep them, for that printer, plate and material, naming the proven
/// baseline it would replace when there is one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BaselineOffer {
    pub printer_id: String,
    pub plate_type: String,
    pub material_id: String,
    #[serde(default)]
    pub replaces: Option<ReplacedBaseline>,
}

/// The offer of a job ([`BaselineOffer`]); `None` when keeping its settings would be refused,
/// and when the proven baselines file cannot be read (keeping reads it too, and fails then).
pub(crate) fn baseline_offer(store: &Store, data: &DataDir, job_id: &str) -> Option<BaselineOffer> {
    let entry = baseline_of(store, job_id).ok()?;
    // Keeping reads the same file and fails on one that cannot be read: then there is no offer.
    let replaces = crate::modeling::BaselineStore::new(data.root())
        .find(&entry.printer_id, &entry.plate_type, &entry.material_id)
        .ok()?
        .map(|old| ReplacedBaseline {
            printed_on: old.printed_on,
            source: old.source,
        });
    Some(BaselineOffer {
        printer_id: entry.printer_id,
        plate_type: entry.plate_type,
        material_id: entry.material_id,
        replaces,
    })
}

/// The proven baseline the print job `job_id` gives: its decision's sticking settings, for the
/// printer, plate and material of its newest report, dated that report's day. Refused
/// (`OutcomeError::Invalid`, naming the field) unless the newest report says the print came
/// out fine, it went to a real printer, it was the whole part on a chosen plate, and its
/// decision holds sticking settings a baseline can hold (level 0 to 2, brim none or outer).
/// The values come from the decision alone, never from the plan as it is now.
pub(crate) fn baseline_of(
    store: &Store,
    job_id: &str,
) -> Result<crate::modeling::ProvenBaseline, OutcomeError> {
    let job = store.print_job(job_id)?;
    let reports = store.print_outcomes_of_job(&job.id)?;
    let invalid = |text: &str| OutcomeError::Invalid(text.to_owned());
    let newest = reports.first().ok_or_else(|| {
        invalid(
            "job: a baseline is kept only from a print whose newest report says it printed fine",
        )
    })?;
    if newest.outcome != "fine" {
        return Err(invalid(
            "job: a baseline is kept only from a print whose newest report says it printed fine",
        ));
    }
    if newest.simulated {
        return Err(invalid(
            "job: a print on the simulated printer printed nothing, so it proves no sticking settings",
        ));
    }
    if newest.test_piece.is_some() {
        return Err(invalid(
            "job: a test piece proves no sticking settings for the whole part; keep them from a \
             print of the whole part",
        ));
    }
    let Some(plate_type) = newest.plate_type.clone() else {
        return Err(invalid("job: the print was sliced without a chosen plate"));
    };
    let sticking = stored_decision(store, &job)?
        .and_then(|decision| decision.sticking)
        .ok_or_else(|| {
            invalid(
                "sticking: this print keeps no sticking settings (its plan was blocked or no \
                 longer the plate's plan when it was confirmed, or it was confirmed before \
                 Hotend kept them)",
            )
        })?;
    let values: crate::modeling::BaselineFields =
        serde_json::from_value(Value::Object(sticking.into_iter().collect())).map_err(|_| {
            invalid("sticking: this print's sticking settings are not ones a baseline holds")
        })?;
    let entry = crate::modeling::ProvenBaseline {
        printer_id: newest.printer_id.clone(),
        plate_type,
        material_id: newest.material_id.clone(),
        printed_on: proofs::day_of(newest.created_at_ms),
        source: KEPT_SOURCE.to_owned(),
        values,
        recorded_at_ms: 0,
    };
    entry.to_input().map_err(|error| {
        OutcomeError::Invalid(format!(
            "sticking: these sticking settings cannot be a proven baseline: {error}"
        ))
    })?;
    Ok(entry)
}

#[cfg(test)]
mod answer_tests;
#[cfg(test)]
mod fix_tests;
#[cfg(test)]
mod tests;

impl Proofs {
    /// The reports of a project that can prove a guess ([`Proofs::new`]), each with its
    /// print's decision (stored, or recomputed for an older print). A report that cannot be
    /// read with its print is left out.
    pub(crate) fn load(store: &Store, data: &DataDir, project_id: &str) -> Self {
        let Ok(reports) = store.print_outcomes_of_project(project_id) else {
            return Self::default();
        };
        let mut seen = BTreeSet::new();
        let mut kept = Vec::new();
        for report in reports {
            // Newest first: the first report of each print is its newest.
            if !seen.insert(report.job_id.clone()) {
                continue;
            }
            let Ok(job) = store.print_job(&report.job_id) else {
                continue;
            };
            if let Ok(Some(decision)) = decision_for(store, data, &job) {
                kept.push((report, decision));
            }
        }
        Self::new(kept)
    }
}
