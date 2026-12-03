//! The guessed sizes a version rests on, as a person reads them before a print: each with
//! its label, its value, its unit and what to measure.
//!
//! Guarantees:
//! - The order is the one every list of guesses keeps (the design verdict, the proof, the
//!   Print review, the native confirmation, the print verdict and summary): first the
//!   guesses a requirement of the contract rests on, in the contract's order, then the
//!   guessed sizes no requirement lists, in the order the engine asks about them, then any
//!   other guessed size. Each guess is listed once.
//! - Read from the engine's typed result: the parameters' specs and values, and the
//!   questions (whose order is the contract's). What to measure is the requirement's own
//!   `note` where the model wrote one (the contract check's `data.note`), as one line of
//!   visible characters of at most [`MEASURE_CHARS`]; otherwise a fixed sentence.
//! - A list that is shown is bounded: at most [`GUESS_LINES`] lines, then one line that
//!   counts the rest; the cut is from the end, so the guesses a requirement rests on are the
//!   last to go.

use serde::{Deserialize, Serialize};

use crate::engine::EngineResult;

/// How many guesses get a line each before the rest are counted in one line.
pub const GUESS_LINES: usize = 6;
/// The longest note, in characters, that says what to measure.
pub const MEASURE_CHARS: usize = 200;
/// What to measure for a guess a requirement rests on that has no note.
pub const MEASURE_RESTING: &str = "measure the real thing it stands for";
/// What to measure for a guessed size no requirement lists.
pub const MEASURE_UNLISTED: &str = "measure the real thing it stands for, or change it in Sizes";

/// One guessed size of a version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Guess {
    /// The size's label.
    pub label: String,
    /// The value the version was built with.
    pub value: f64,
    /// `mm`, `deg`, `count` or `ratio`.
    pub unit: String,
    /// What to measure, in plain words, with no full stop.
    pub question: String,
    /// The requirement of the contract it rests on; `None` for a size no requirement lists.
    #[serde(default)]
    pub requirement: Option<String>,
}

impl Guess {
    /// "Camera width 60 mm": the label, the value and the unit (none for a count or a ratio).
    pub fn words(&self) -> String {
        let value = number(self.value);
        match self.unit.as_str() {
            "mm" | "deg" => format!("{} {value} {}", self.label, self.unit),
            _ => format!("{} {value}", self.label),
        }
    }
}

/// A value as a person writes it: no trailing zeros, at most three decimals.
fn number(value: f64) -> String {
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

/// The guessed sizes of `result`, in the order of the module's guarantees.
pub fn guesses(result: &EngineResult) -> Vec<Guess> {
    let questions = result.questions.as_deref().unwrap_or_default();
    let unlisted_id = |requirement: &str, params: &[String]| {
        requirement
            .strip_prefix("param_")
            .is_some_and(|name| params == [name])
    };
    let mut out: Vec<Guess> = Vec::new();
    let mut add = |name: &str, requirement: Option<&str>| {
        let Some(spec) = result.param_specs.get(name) else {
            return;
        };
        if spec.provenance != "guessed" {
            return;
        }
        let question = match requirement {
            Some(id) => note_of(result, id).unwrap_or_else(|| MEASURE_RESTING.to_owned()),
            None => MEASURE_UNLISTED.to_owned(),
        };
        out.push(Guess {
            label: crate::research::plain(&spec.label, 80),
            value: result.params.get(name).copied().unwrap_or(spec.default),
            unit: spec.unit.clone(),
            question,
            requirement: requirement.map(str::to_owned),
        });
    };
    let mut names: Vec<&str> = Vec::new();
    // Those a requirement rests on, in the contract's order.
    for question in questions {
        if unlisted_id(&question.requirement, &question.guessed_params) {
            continue;
        }
        for name in &question.guessed_params {
            if !names.contains(&name.as_str()) {
                names.push(name);
                add(name, Some(&question.requirement));
            }
        }
    }
    // Then those no requirement lists, as the engine asks about them, then any other.
    let asked = questions
        .iter()
        .filter(|q| unlisted_id(&q.requirement, &q.guessed_params))
        .flat_map(|q| q.guessed_params.iter().map(String::as_str));
    let rest: Vec<&str> = asked
        .chain(result.param_specs.keys().map(String::as_str))
        .collect();
    for name in rest {
        if !names.contains(&name) {
            names.push(name);
            add(name, None);
        }
    }
    out
}

/// The note of the contract requirement `id`, as one line, when the model wrote one.
fn note_of(result: &EngineResult, id: &str) -> Option<String> {
    result
        .checks
        .iter()
        .filter(|check| check.id == "contract")
        .find(|check| check.data["requirement"].as_str() == Some(id))
        .and_then(|check| check.data["note"].as_str())
        .map(|note| crate::research::plain(note, MEASURE_CHARS))
        .map(|note| note.trim_end_matches(['.', ' ']).to_owned())
        .filter(|note| !note.is_empty())
}

/// The guesses a list shows, at most [`GUESS_LINES`], and how many more there are: the cut
/// is from the end.
pub fn shown(guesses: &[Guess]) -> (&[Guess], usize) {
    if guesses.len() <= GUESS_LINES {
        (guesses, 0)
    } else {
        (&guesses[..GUESS_LINES], guesses.len() - GUESS_LINES)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::{Value, json};

    fn spec(label: &str, value: f64, provenance: &str) -> Value {
        json!({"default": value, "min": 0.0, "max": 100.0, "unit": "mm", "label": label,
               "provenance": provenance})
    }

    /// A synthetic case of 100 x 60 x 10 mm with guessed opening sizes: the contract names
    /// camera height first (with a note), then camera width (without); the lip and the slot
    /// count no requirement lists.
    fn case() -> EngineResult {
        let row = |id: &str, note: &str| {
            json!({"id": "contract", "status": "warn", "severity": "error", "message": "m",
                   "part": "case", "data": {"requirement": id, "note": note}})
        };
        let question = |id: &str, params: &[&str]| json!({"requirement": id, "text": "t", "guessed_params": params});
        serde_json::from_value(json!({
            "protocol": 0, "op": "build", "status": "ok", "error": null,
            "params": {"cam_w": 60.0, "cam_h": 21.5, "lip": 2.0, "slots": 4.0, "wall": 2.0},
            "param_specs": {
                "cam_w": spec("Camera width", 60.0, "guessed"),
                "cam_h": spec("Camera height", 20.0, "guessed"),
                "lip": spec("Lip", 2.0, "guessed"),
                "slots": {"default": 4.0, "unit": "count", "label": "Slots",
                          "provenance": "guessed"},
                "wall": spec("Wall", 2.0, "style"),
            },
            "checks": [row("camera_height", "the bump, to where the back is flat.\nThen"),
                       row("camera_width", "")],
            "questions": [question("camera_height", &["cam_h"]),
                          question("camera_width", &["cam_w", "cam_h"]),
                          question("param_slots", &["slots"]),
                          question("param_lip", &["lip"]),
                          question("sample_phone_usb_c", &[])],
        }))
        .unwrap()
    }

    #[test]
    fn the_guesses_a_requirement_rests_on_come_first_and_each_once() {
        let found = guesses(&case());
        let words: Vec<String> = found.iter().map(Guess::words).collect();
        assert_eq!(
            words,
            [
                "Camera height 21.5 mm",
                "Camera width 60 mm",
                "Slots 4",
                "Lip 2 mm"
            ]
        );
        assert_eq!(
            found[0].question,
            "the bump, to where the back is flat. Then"
        );
        assert_eq!(found[0].requirement.as_deref(), Some("camera_height"));
        assert_eq!(found[1].question, MEASURE_RESTING);
        assert_eq!(found[2].question, MEASURE_UNLISTED);
        assert_eq!(found[2].requirement, None);
    }

    #[test]
    fn a_result_without_questions_lists_its_guessed_sizes_and_nothing_else() {
        let mut result = case();
        result.questions = None;
        let labels: Vec<String> = guesses(&result).into_iter().map(|g| g.label).collect();
        assert_eq!(labels, ["Camera height", "Camera width", "Lip", "Slots"]);
        result
            .param_specs
            .retain(|_, spec| spec.provenance != "guessed");
        assert!(guesses(&result).is_empty());
    }

    #[test]
    fn a_shown_list_is_cut_from_the_end() {
        let mut result = case();
        for index in 0..8 {
            let name = format!("extra_{index}");
            result.param_specs.insert(
                name.clone(),
                serde_json::from_value(spec(&format!("Extra {index}"), 1.0, "guessed")).unwrap(),
            );
        }
        let all = guesses(&result);
        assert_eq!(all.len(), 12);
        let (lines, more) = shown(&all);
        assert_eq!(more, 6);
        // The guesses a requirement rests on are never the ones cut.
        assert_eq!(lines[0].requirement.as_deref(), Some("camera_height"));
        assert_eq!(lines[1].requirement.as_deref(), Some("camera_width"));
        assert_eq!(lines.len(), GUESS_LINES);
    }
}
