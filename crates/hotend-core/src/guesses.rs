//! The guesses a version rests on, as a person reads them before a print: each guessed size
//! with its label, its value and its unit, and each open question with no size behind it
//! with the question's own text.
//!
//! Guarantees:
//! - The list is the window's (`proof.ts` `guessesOf`), entry for entry and in the same
//!   order; one fixture read by both sides pins it (`tests/fixtures/guesses.json`). It is
//!   built from the engine's questions, in the engine's order, every open question once:
//!   - a question with guessed sizes gives one entry per size (each size once);
//!   - a question with no size behind it (a requirement that is itself a guess, a fit not
//!     yet tried on this printer that cannot be checked, a bought device's number) gives
//!     one entry with the question's text and no value;
//!   - then the guessed sizes no requirement lists, in the order the engine asks about them,
//!     then any other guessed size.
//!
//!   As in the window, a question whose requirement is shown as not met is a problem, not a
//!   guess (its sizes come with the unlisted ones), and a checkable fit with no guessed size
//!   (drawn with the printer's guessed clearances) is a note.
//! - Text from outside is one line of visible characters, clipped: a label to
//!   [`LABEL_CHARS`], a requirement's note to [`NOTE_CHARS`], a question to
//!   [`QUESTION_CHARS`]. A question is made readable as in the window (`readable`): ids in
//!   quotes or backticks become words.
//! - A guessed size names its parameter (`name`): what a report of a print and a proof of a guess
//!   are keyed by. An entry with no size behind it has none.
//! - A value is written with at most three decimals; degrees as "°", a count or a ratio with
//!   no unit word ([`Guess::words`]). "deg" is only the stored unit's name.
//! - The line of an entry is the same in the native confirmation, the Print review and the
//!   CLI ([`Guess::line_with`]): "Guess: <label> <value> <unit>, measure the real thing it
//!   stands for, or change it in Sizes", then ". Note: <note>" when the requirement has one;
//!   "To measure: <question>" for an entry with no size.
//! - A list that is shown is bounded: at most [`GUESS_LINES`] lines, then one line that
//!   counts the rest. Which entries get a line is decided here only ([`shown`]; the window's
//!   `shownGuesses` mirrors it, the shared fixture pins both): a list of [`GUESS_LINES`] or
//!   fewer is shown whole, in its order. A longer one takes turns between two queues, each in
//!   the list's order, starting with the first: the entries with no size behind them (a
//!   device's question, a requirement that is itself a guess), and the guessed sizes a
//!   requirement rests on. When one queue is empty the other fills the rest; guessed sizes no
//!   requirement lists get a line only when both are empty. The lines are in the order
//!   picked.

use serde::{Deserialize, Serialize};

use crate::engine::{CheckStatus, EngineResult};

/// How many guesses get a line each before the rest are counted in one line.
pub const GUESS_LINES: usize = 6;
/// The longest label of a guessed size, in characters.
pub const LABEL_CHARS: usize = 80;
/// The longest note of a requirement, in characters.
pub const NOTE_CHARS: usize = 200;
/// The longest question with no size behind it, in characters.
pub const QUESTION_CHARS: usize = 300;
/// What to do about a guessed size: the fixed sentence's ask, after the size.
pub const MEASURE: &str = "measure the real thing it stands for, or change it in Sizes";
/// The label of a line of a guessed size, and of the line that counts the rest.
pub const GUESS_LABEL: &str = "Guess";
/// The label of a line of a question with no size behind it.
pub const ASKED_LABEL: &str = "To measure";
/// What follows the range of a guessed size a person set outside it: the range is Hotend's
/// choice, not a limit of the real thing (the window's measure row gives a hint of its own,
/// `S.sizes.beyondGuess`, since there "Use my measurement" is the way through).
pub const WIDEN: &str = "That range is Hotend's own choice for a guess: ask Hotend to widen it.";

/// The refusal a person reads when `value` for the guessed size `name` of `result` is
/// outside its declared range: "<label> goes from <min> to <max> <unit>. That range is
/// Hotend's own choice for a guess: ask Hotend to widen it." (the unit as the window writes
/// it: "°" right after the number for degrees, none for a count or a ratio). `None` when
/// the size is not guessed,
/// has no range on both sides, or `value` is inside it: the engine's own words stand then.
/// Nothing here loosens the range; the engine still refuses the value.
pub fn range_refusal(result: &EngineResult, name: &str, value: f64) -> Option<String> {
    let spec = result.param_specs.get(name)?;
    if spec.provenance != "guessed" {
        return None;
    }
    let (min, max) = (spec.min?, spec.max?);
    if (min..=max).contains(&value) {
        return None;
    }
    let unit = match spec.unit.as_str() {
        "deg" | "°" => "°",
        "count" | "ratio" => "",
        other => other,
    };
    let unit = match unit {
        "" => String::new(),
        "°" => "°".to_owned(),
        other => format!(" {}", crate::research::plain(other, 8)),
    };
    Some(format!(
        "{} goes from {} to {}{unit}. {WIDEN}",
        crate::research::plain(&spec.label, LABEL_CHARS),
        number(min),
        number(max)
    ))
}

/// One guess of a version: a guessed size, or an open question with no size behind it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Guess {
    /// A guessed size: its label. A question with no size behind it: the question's text.
    pub label: String,
    /// The value the version was built with; `None` for a question with no size behind it.
    #[serde(default)]
    pub value: Option<f64>,
    /// `mm`, `deg`, `count`, `ratio` or `g`. Empty without a value.
    #[serde(default)]
    pub unit: String,
    /// The note of the requirement the size rests on, when the model wrote one.
    #[serde(default)]
    pub note: Option<String>,
    /// The engine's question it comes from (a requirement, a device's number); `None` for a
    /// guessed size no requirement lists.
    #[serde(default)]
    pub requirement: Option<String>,
    /// The name of the guessed size (its parameter); `None` for a question with no size
    /// behind it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Guess {
    /// "Camera width 60 mm", "Angle 30°", "Slots 4": the label, the value and the unit (none
    /// for a count or a ratio). `None` for a question with no size behind it.
    pub fn words(&self) -> Option<String> {
        self.words_with(&|text: &str, _| text.to_owned())
    }

    fn words_with(&self, clean: &dyn Fn(&str, usize) -> String) -> Option<String> {
        let value = number(self.value?);
        let label = clean(&self.label, LABEL_CHARS);
        Some(match self.unit.as_str() {
            "mm" | "g" => format!("{label} {value} {}", self.unit),
            "deg" | "°" => format!("{label} {value}°"),
            _ => format!("{label} {value}"),
        })
    }

    /// The line of the entry, as its label and its text, with every piece of outside text
    /// passed through `clean` (the text, the most characters): the native confirmation's
    /// own cleaning, or [`crate::research::plain`].
    pub fn line_with(&self, clean: impl Fn(&str, usize) -> String) -> (&'static str, String) {
        match self.words_with(&clean) {
            Some(words) => {
                let note = self
                    .note
                    .as_deref()
                    .map(|note| clean(note, NOTE_CHARS))
                    .filter(|note| !note.is_empty());
                let text = match note {
                    Some(note) => format!("{words}, {MEASURE}. Note: {note}"),
                    None => format!("{words}, {MEASURE}"),
                };
                (GUESS_LABEL, text)
            }
            None => (ASKED_LABEL, clean(&self.label, QUESTION_CHARS)),
        }
    }
}

/// The line that counts the guesses a shown list leaves out.
pub fn more_line(more: usize) -> (&'static str, String) {
    (GUESS_LABEL, format!("and {more} more"))
}

/// The lines of `guesses` as "<label>: <text>", bounded as every shown list is: the CLI's
/// and the tests' form of what the confirmation and the Print review show.
pub fn lines(guesses: &[Guess]) -> Vec<String> {
    let (shown, more) = shown(guesses);
    shown
        .iter()
        .map(|guess| guess.line_with(crate::research::plain))
        .chain((more > 0).then(|| more_line(more)))
        .map(|(label, text)| format!("{label}: {text}"))
        .collect()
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

/// The guesses of `result`, in the order of the module's guarantees.
pub fn guesses(result: &EngineResult) -> Vec<Guess> {
    let questions = result.questions.as_deref().unwrap_or_default();
    let unlisted_id = |requirement: &str, params: &[String]| {
        requirement
            .strip_prefix("param_")
            .is_some_and(|name| params == [name])
    };
    let guessed = |name: &str| {
        result
            .param_specs
            .get(name)
            .is_some_and(|spec| spec.provenance == "guessed")
    };
    let size = |name: &str, requirement: Option<&str>| {
        let spec = &result.param_specs[name];
        Guess {
            label: crate::research::plain(&spec.label, LABEL_CHARS),
            value: Some(result.params.get(name).copied().unwrap_or(spec.default)),
            unit: spec.unit.clone(),
            note: requirement.and_then(|id| note_of(result, id)),
            requirement: requirement.map(str::to_owned),
            name: Some(name.to_owned()),
        }
    };
    let mut out: Vec<Guess> = Vec::new();
    let mut names: Vec<&str> = Vec::new();
    // The questions a requirement or a device asks, in the engine's order.
    for question in questions {
        if unlisted_id(&question.requirement, &question.guessed_params)
            || !open(result, &question.requirement, &question.guessed_params)
        {
            continue;
        }
        let sized: Vec<&str> = question
            .guessed_params
            .iter()
            .map(String::as_str)
            .filter(|name| guessed(name))
            .collect();
        if sized.is_empty() {
            let text = readable(&crate::research::plain(&question.text, QUESTION_CHARS));
            out.push(Guess {
                label: if text.is_empty() {
                    question.requirement.replace('_', " ")
                } else {
                    text
                },
                value: None,
                unit: String::new(),
                note: None,
                requirement: Some(question.requirement.clone()),
                name: None,
            });
            continue;
        }
        for name in sized {
            if !names.contains(&name) {
                names.push(name);
                out.push(size(name, Some(&question.requirement)));
            }
        }
    }
    // Then the guessed sizes no requirement lists (or whose requirement is not met), as the
    // engine asks about them, then any other.
    let rest: Vec<&str> = questions
        .iter()
        .flat_map(|q| q.guessed_params.iter().map(String::as_str))
        .chain(result.param_specs.keys().map(String::as_str))
        .collect();
    for name in rest {
        if guessed(name) && !names.contains(&name) {
            names.push(name);
            out.push(size(name, None));
        }
    }
    out
}

/// Whether the question of `requirement` is open to the person, as the window shows it: not
/// when its contract row is no warning, is not met (a problem), or is a checkable fit with no
/// guessed size (a note). A question with no contract row (a device's) is open.
fn open(result: &EngineResult, requirement: &str, params: &[String]) -> bool {
    let Some(row) = result
        .checks
        .iter()
        .filter(|check| check.id == "contract")
        .find(|check| check.data["requirement"].as_str() == Some(requirement))
    else {
        return true;
    };
    let data = &row.data;
    let named = params
        .iter()
        .any(|name| result.param_specs.contains_key(name));
    let note = !named
        && data["requirement_kind"].as_str() == Some("fit")
        && data["not_checkable"].as_bool() != Some(true);
    row.status == CheckStatus::Warn && data["met"].as_bool() != Some(false) && !note
}

/// The note of the contract requirement `id`, as one line, when the model wrote one.
fn note_of(result: &EngineResult, id: &str) -> Option<String> {
    result
        .checks
        .iter()
        .filter(|check| check.id == "contract")
        .find(|check| check.data["requirement"].as_str() == Some(id))
        .and_then(|check| check.data["note"].as_str())
        .map(|note| crate::research::plain(note, NOTE_CHARS))
        .map(|note| note.trim_end_matches(['.', ' ']).to_owned())
        .filter(|note| !note.is_empty())
}

/// The guesses a list shows, at most [`GUESS_LINES`] in the order picked, and how many more
/// there are. Up to [`GUESS_LINES`] entries: all of them, in their order. More: turns between
/// the entries with no size behind them and the guessed sizes a requirement rests on, each
/// queue in the list's order and the first queue first; when one is empty the other fills
/// the rest, and the guessed sizes no requirement lists come only after both.
pub fn shown(guesses: &[Guess]) -> (Vec<&Guess>, usize) {
    if guesses.len() <= GUESS_LINES {
        return (guesses.iter().collect(), 0);
    }
    let mut asked = guesses.iter().filter(|guess| guess.value.is_none());
    let mut resting = guesses
        .iter()
        .filter(|guess| guess.value.is_some() && guess.requirement.is_some());
    let unlisted = guesses
        .iter()
        .filter(|guess| guess.value.is_some() && guess.requirement.is_none());
    let mut picked: Vec<&Guess> = Vec::with_capacity(GUESS_LINES);
    let mut asked_next = true;
    while picked.len() < GUESS_LINES {
        let next = if asked_next {
            asked.next().or_else(|| resting.next())
        } else {
            resting.next().or_else(|| asked.next())
        };
        let Some(guess) = next else { break };
        picked.push(guess);
        asked_next = !asked_next;
    }
    let room = GUESS_LINES - picked.len();
    picked.extend(unlisted.take(room));
    (picked, guesses.len() - GUESS_LINES)
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The engine's sentence made readable as the window makes it (`proof.ts` `readable`):
/// `a_name` and 'a_name' become "a name", mm2 and mm3 "mm²" and "mm³", "2 x 3" "2 × 3",
/// "part(s)" "parts", and NOT "not".
pub fn readable(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    // `name`: the name, its underscores spaces.
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`'
            && let Some(end) = chars[i + 1..].iter().position(|&c| c == '`')
        {
            out.extend(
                chars[i + 1..i + 1 + end]
                    .iter()
                    .map(|&c| if c == '_' { ' ' } else { c }),
            );
            i += end + 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    // 'name' of letters, digits, underscores and dots: the name, each run of underscores and
    // dots one space, trimmed.
    let chars = out;
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\'' {
            let run = chars[i + 1..]
                .iter()
                .take_while(|&&c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
                .count();
            if run > 0 && chars.get(i + 1 + run) == Some(&'\'') {
                let mut name = String::new();
                for &c in &chars[i + 1..i + 1 + run] {
                    if c == '_' || c == '.' {
                        if !name.ends_with(' ') {
                            name.push(' ');
                        }
                    } else {
                        name.push(c);
                    }
                }
                out.extend(name.trim().chars());
                i += run + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    // Whole words: mm2, mm3, NOT; then "<digit> x <digit>" and "word(s)".
    let chars = out;
    let mut out = String::with_capacity(chars.len());
    let mut i = 0;
    let boundary_before = |i: usize| i == 0 || !is_word(chars[i - 1]);
    let boundary_after = |end: usize| end >= chars.len() || !is_word(chars[end]);
    while i < chars.len() {
        let rest: String = chars[i..chars.len().min(i + 4)].iter().collect();
        if boundary_before(i) {
            let mut swapped = false;
            for (word, with) in [("mm2", "mm²"), ("mm3", "mm³"), ("NOT", "not")] {
                if rest.starts_with(word) && boundary_after(i + word.len()) {
                    out.push_str(with);
                    i += word.len();
                    swapped = true;
                    break;
                }
            }
            if swapped {
                continue;
            }
        }
        if i > 0
            && chars[i - 1].is_ascii_digit()
            && rest.starts_with(" x ")
            && chars.get(i + 3).is_some_and(char::is_ascii_digit)
        {
            out.push_str(" × ");
            i += 3;
            continue;
        }
        if i > 0 && is_word(chars[i - 1]) && rest.starts_with("(s)") {
            out.push('s');
            i += 3;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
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
                          question("param_lip", &["lip"])],
        }))
        .unwrap()
    }

    #[test]
    fn the_guesses_a_requirement_rests_on_come_first_and_each_once() {
        let found = guesses(&case());
        let words: Vec<String> = found.iter().filter_map(Guess::words).collect();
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
            found[0].note.as_deref(),
            Some("the bump, to where the back is flat. Then")
        );
        assert_eq!(found[0].requirement.as_deref(), Some("camera_height"));
        // Each guessed size carries its parameter's name.
        let names: Vec<Option<&str>> = found.iter().map(|g| g.name.as_deref()).collect();
        assert_eq!(
            names,
            [Some("cam_h"), Some("cam_w"), Some("slots"), Some("lip")]
        );
        assert_eq!(found[1].note, None);
        assert_eq!(found[2].requirement, None);
        // The lines: the fixed ask after the size, the note after it, never "To measure:".
        assert_eq!(
            lines(&found),
            [
                "Guess: Camera height 21.5 mm, measure the real thing it stands for, or change \
                 it in Sizes. Note: the bump, to where the back is flat. Then",
                "Guess: Camera width 60 mm, measure the real thing it stands for, or change it \
                 in Sizes",
                "Guess: Slots 4, measure the real thing it stands for, or change it in Sizes",
                "Guess: Lip 2 mm, measure the real thing it stands for, or change it in Sizes",
            ]
        );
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
    fn the_guessed_sizes_no_requirement_lists_are_the_first_left_out() {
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
        let (shown_now, more) = shown(&all);
        assert_eq!(more, 6);
        // The guesses a requirement rests on are never the ones cut.
        assert_eq!(shown_now[0].requirement.as_deref(), Some("camera_height"));
        assert_eq!(shown_now[1].requirement.as_deref(), Some("camera_width"));
        assert_eq!(shown_now.len(), GUESS_LINES);
        assert_eq!(lines(&all).last().unwrap(), "Guess: and 6 more");
    }

    /// The fixture the window's test reads too (`apps/desktop/tests/guesses-shared.test.ts`):
    /// the same entries in the same order, the same lines, the same bound.
    #[test]
    fn the_shared_fixture_gives_the_entries_the_window_gives() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/guesses.json")).unwrap();
        assert_eq!(fixture["guess_lines"], json!(GUESS_LINES));
        let result: EngineResult = serde_json::from_value(fixture["result"].clone()).unwrap();
        let found = guesses(&result);
        let expected: Vec<Guess> = serde_json::from_value(fixture["entries"].clone()).unwrap();
        assert_eq!(found, expected);
        let shown_lines: Vec<String> = serde_json::from_value(fixture["lines"].clone()).unwrap();
        assert_eq!(lines(&found), shown_lines);
    }

    /// The fixture's proven guesses leave the list by the window's key (a size by its name, a
    /// question by its requirement), and their lines say they rest on the person's report.
    #[test]
    fn the_shared_fixture_leaves_out_the_proven_entries_as_the_window_does() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/guesses.json")).unwrap();
        let result: EngineResult = serde_json::from_value(fixture["result"].clone()).unwrap();
        let all = guesses(&result);
        let proven: Vec<crate::outcomes::ProvenGuess> =
            serde_json::from_value(fixture["proven"].clone()).unwrap();
        let left: Vec<usize> = serde_json::from_value(fixture["proven_left"].clone()).unwrap();
        let expected: Vec<Guess> = left.iter().map(|at| all[*at].clone()).collect();
        assert_eq!(
            crate::outcomes::without_proven(all.clone(), &proven),
            expected
        );
        let lines: Vec<String> = serde_json::from_value(fixture["proven_lines"].clone()).unwrap();
        assert_eq!(crate::outcomes::proven_lines(&proven), lines);
        for word in ["will fit", "will print", "fine", " ok", "safe"] {
            assert!(!lines.join("\n").to_lowercase().contains(word), "{word}");
        }
    }

    /// An entry of a list written as one letter (`a`: no size behind it, `s`: a guessed size
    /// a requirement rests on, `u`: a guessed size no requirement lists), labelled with its
    /// place: the shared fixture's `picks`, which the window's test builds the same way.
    fn lettered(kinds: &str) -> Vec<Guess> {
        kinds
            .chars()
            .enumerate()
            .map(|(index, kind)| Guess {
                label: index.to_string(),
                value: (kind != 'a').then_some(1.0),
                unit: if kind == 'a' { "" } else { "mm" }.to_owned(),
                note: None,
                requirement: (kind != 'u').then(|| format!("r{index}")),
                name: None,
            })
            .collect()
    }

    /// Which entries of a long list get a line: turns between the two queues, the first one
    /// first, the other filling in when one is empty, the unlisted sizes last; a short list
    /// whole and in its order. The window's test reads the same cases.
    #[test]
    fn the_shared_fixture_picks_the_lines_the_window_picks() {
        let fixture: Value =
            serde_json::from_str(include_str!("../tests/fixtures/guesses.json")).unwrap();
        let cases = fixture["picks"].as_array().unwrap();
        assert!(cases.len() >= 6);
        for case in cases {
            let kinds = case["kinds"].as_str().unwrap();
            let all = lettered(kinds);
            let (picked, more) = shown(&all);
            let at: Vec<usize> = picked
                .iter()
                .map(|guess| guess.label.parse().unwrap())
                .collect();
            let expected: Vec<usize> = serde_json::from_value(case["picked"].clone()).unwrap();
            assert_eq!(at, expected, "{kinds}");
            assert_eq!(json!(more), case["more"], "{kinds}");
            assert_eq!(picked.len() + more, all.len(), "{kinds}");
        }
        // The fixture's own list holds more than three of each queue and some unlisted sizes,
        // and its lines show both queues side by side.
        let result: EngineResult = serde_json::from_value(fixture["result"].clone()).unwrap();
        let found = guesses(&result);
        let count = |keep: &dyn Fn(&Guess) -> bool| found.iter().filter(|g| keep(g)).count();
        assert!(count(&|g| g.value.is_none()) > 3);
        assert!(count(&|g| g.value.is_some() && g.requirement.is_some()) > 3);
        assert!(count(&|g| g.requirement.is_none()) >= 2);
        let (picked, _) = shown(&found);
        let kinds: Vec<bool> = picked.iter().map(|g| g.value.is_none()).collect();
        assert_eq!(kinds, [true, false, true, false, true, false]);
    }

    #[test]
    fn a_question_is_made_readable_as_the_window_makes_it() {
        for (raw, read) in [
            (
                "Strap slot of 'case' was guessed",
                "Strap slot of case was guessed",
            ),
            (
                "the `camera_plateau` of 'phone_case.v2'",
                "the camera plateau of phone case v2",
            ),
            (
                "a 60 x 20 mm face, 3 mm2, 2 hole(s)",
                "a 60 × 20 mm face, 3 mm², 2 holes",
            ),
            (
                "NOT a NOTE; the case's opening",
                "not a NOTE; the case's opening",
            ),
            ("an open 'quote and `tick", "an open 'quote and `tick"),
        ] {
            assert_eq!(readable(raw), read, "{raw}");
        }
    }

    /// A guessed size set outside its range is refused with its range and the ask to widen
    /// it; a size that is not guessed, one inside its range, or one without a range on both
    /// sides keeps the engine's own words.
    #[test]
    fn a_guessed_size_outside_its_range_says_the_range_is_hotends_choice() {
        let mut result = case();
        assert_eq!(
            range_refusal(&result, "cam_w", 120.0).unwrap(),
            "Camera width goes from 0 to 100 mm. That range is Hotend's own choice for a \
             guess: ask Hotend to widen it."
        );
        assert!(range_refusal(&result, "cam_w", -0.5).is_some());
        assert_eq!(range_refusal(&result, "cam_w", 100.0), None);
        assert_eq!(range_refusal(&result, "wall", 120.0), None);
        assert_eq!(range_refusal(&result, "slots", 120.0), None);
        assert_eq!(range_refusal(&result, "nothing", 120.0), None);
        let angle = result.param_specs.get_mut("lip").unwrap();
        angle.unit = "deg".into();
        angle.label = "Tilt".into();
        angle.min = Some(12.5);
        angle.max = Some(45.0);
        assert_eq!(
            range_refusal(&result, "lip", 50.0).unwrap(),
            "Tilt goes from 12.5 to 45°. That range is Hotend's own choice for a guess: ask \
             Hotend to widen it."
        );
        for word in ["will fit", "fine", " ok", "safe"] {
            assert!(!WIDEN.to_lowercase().contains(word), "{word}");
        }
    }

    #[test]
    fn degrees_are_written_with_the_degree_sign_and_counts_without_a_unit() {
        let guess = |unit: &str, value: f64| Guess {
            label: "Angle".into(),
            value: Some(value),
            unit: unit.into(),
            note: None,
            requirement: None,
            name: None,
        };
        assert_eq!(guess("deg", 30.0).words().unwrap(), "Angle 30°");
        assert_eq!(guess("count", 4.0).words().unwrap(), "Angle 4");
        assert_eq!(guess("ratio", 0.25).words().unwrap(), "Angle 0.25");
        assert_eq!(guess("mm", 1.5).words().unwrap(), "Angle 1.5 mm");
        let mass = Guess {
            label: "Load".into(),
            ..guess("g", 105.25)
        };
        assert_eq!(mass.words().unwrap(), "Load 105.25 g");
    }
}
