//! The AI check of a followed print's camera pictures ([`crate::camera_stills`]): which
//! pictures go to the person's model, what is sent with them, and how the answer is read.
//!
//! Guarantees:
//! - Nothing is sent unless the camera is on, its AI check is on (it is by default once the
//!   camera is on), a provider and model are chosen and the provider takes pictures (the
//!   providers [`crate::review::offered`] names). The switch in Settings is the only standing
//!   agreement; the card says where the pictures go and what a look costs ([`cost_sentence`]).
//! - A print gets at most `ai_checks_per_print` looks (3, 5 or 10). The last of them is kept
//!   for its end; the others go to the first layer and then over the print's layers evenly
//!   ([`due`]).
//! - A look is one request with the fixed instructions ([`CAMERA_CHECK_PROMPT`]), a short
//!   text naming the moment, and the still drawn again as a PNG of [`CHECK_SIDE`] pixels on
//!   its long side, drawn smaller until it fits under [`MAX_SENT_BYTES`]; the size sent is
//!   recorded. The end's look adds one overview: up to [`OVERVIEW_TILES`] earlier stills,
//!   evenly spread in time order with the first and the last of them always among them, laid
//!   out three by three ([`overview_picks`]).
//! - The answer is one JSON object `{reading, kind, sentence}` and nothing else; an unknown
//!   field, reading or kind makes it unreadable. The sentence is cleaned to one plain line and
//!   clipped to [`SENTENCE_CHARS`] characters; the window shows it in quotes, as the model's
//!   words. A reading never pauses, stops or changes a print.

use serde::{Deserialize, Serialize};

use crate::camera_stills::{Moment, StillEntry};
use crate::egress::ProviderKind;
use crate::research::plain;
use crate::review::{PRICES, PRICES_MONTH, provider_name};

/// The fixed instructions of every look.
pub const CAMERA_CHECK_PROMPT: &str = include_str!("camera_check_prompt.txt");
/// The readings an answer may give.
pub const READINGS: [&str; 3] = ["fine", "worth_a_look", "problem"];
/// The kinds an answer may name.
pub const KINDS: [&str; 9] = [
    "nothing_wrong",
    "not_sticking",
    "spaghetti",
    "warping",
    "stringing",
    "blob",
    "layer_shift",
    "nothing_printed",
    "other",
];
/// The longest sentence kept of an answer.
pub const SENTENCE_CHARS: usize = 160;
/// The most tokens a look may answer with.
pub const CHECK_MAX_TOKENS: u64 = 1_000;
/// The long side of the picture a look sends.
pub const CHECK_SIDE: u32 = 1024;
/// The long sides tried, in order, until the picture fits under [`MAX_SENT_BYTES`].
pub const CHECK_SIDES: [u32; 5] = [1024, 896, 768, 640, 512];
/// The largest picture a look sends: the agent's own limit for one picture.
pub const MAX_SENT_BYTES: usize = 2 * 1024 * 1024;
/// The most earlier stills in the end's overview, and its columns.
pub const OVERVIEW_TILES: usize = 9;
pub const OVERVIEW_COLUMNS: u32 = 3;
/// About how many tokens one look sends (instructions, text and one picture; two pictures at
/// the end) and at most receives, for the cost sentence.
pub const INPUT_TOKENS: [u64; 2] = [1_800, 3_200];
/// The outcomes a look is recorded with.
pub const OUTCOMES: [&str; 5] = ["ok", "refused", "cut", "unreadable", "provider_error"];

/// What a look's answer said, cleaned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub reading: String,
    pub kind: String,
    pub sentence: String,
}

/// A look as the camera's record keeps it with its still.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRecord {
    /// One of [`OUTCOMES`].
    pub outcome: String,
    pub reading: Option<Reading>,
    pub provider: String,
    pub model: String,
    /// The long side and the bytes of the still's picture as sent.
    pub sent_side: u32,
    pub sent_bytes: u64,
    /// How many earlier stills the overview held (the end's look only; 0 otherwise).
    pub overview_stills: u32,
    pub usage: serde_json::Value,
    pub at_ms: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawReading {
    reading: String,
    kind: String,
    sentence: String,
}

/// The reading of an answer; `None` when it is not one JSON object of the form the
/// instructions give (one fence of `json` around it is allowed), or names a reading or kind
/// that is not on the lists, or says nothing.
pub fn parse_answer(text: &str) -> Option<Reading> {
    let mut body = text.trim();
    if let Some(inner) = body
        .strip_prefix("```json")
        .or_else(|| body.strip_prefix("```"))
        .and_then(|rest| rest.strip_suffix("```"))
    {
        body = inner.trim();
    }
    let raw: RawReading = serde_json::from_str(body).ok()?;
    if !READINGS.contains(&raw.reading.as_str()) || !KINDS.contains(&raw.kind.as_str()) {
        return None;
    }
    // `plain` ends a clipped sentence with an ellipsis, one character more.
    let sentence = plain(&raw.sentence, SENTENCE_CHARS - 1);
    (!sentence.is_empty()).then_some(Reading {
        reading: raw.reading,
        kind: raw.kind,
        sentence,
    })
}

/// How a look's answer ends: its outcome and its reading. A refusal and a cut answer give no
/// reading, whatever text came with them.
pub fn outcome_of(answer: &crate::agent::ReviewAnswer) -> (&'static str, Option<Reading>) {
    if answer.error.is_some() {
        return ("provider_error", None);
    }
    match answer.finish_reason.as_deref() {
        Some("content_filter") => ("refused", None),
        Some("length") => ("cut", None),
        _ => match answer.text.as_deref().and_then(parse_answer) {
            Some(reading) => ("ok", Some(reading)),
            None => ("unreadable", None),
        },
    }
}

/// Whether a still taken at `moment` gets a look, when `done` looks of the print happened
/// before and `budget` is the print's number. The end's look is always left for the end; the
/// others go to the first layer and then to the layers `k / (budget - 1)` of the print.
pub fn due(moment: Moment, layer: Option<u32>, total: Option<u32>, done: u32, budget: u32) -> bool {
    if done >= budget {
        return false;
    }
    if moment == Moment::End {
        return true;
    }
    let before_end = budget.saturating_sub(1);
    if done >= before_end {
        return false;
    }
    if moment == Moment::FirstLayer {
        return true;
    }
    match (layer, total) {
        (Some(layer), Some(total)) if total > 0 => {
            u64::from(layer) * u64::from(before_end) >= u64::from(done) * u64::from(total)
        }
        _ => false,
    }
}

/// Which of a print's earlier stills (oldest first) go into the end's overview: all of them
/// up to [`OVERVIEW_TILES`], else that many evenly spread, the first and the last always among
/// them. Fewer than two give no overview.
pub fn overview_picks(earlier: &[StillEntry]) -> Vec<usize> {
    let count = earlier.len();
    if count < 2 {
        return Vec::new();
    }
    if count <= OVERVIEW_TILES {
        return (0..count).collect();
    }
    let mut picks: Vec<usize> = (0..OVERVIEW_TILES)
        .map(|n| (n * (count - 1) + (OVERVIEW_TILES - 1) / 2) / (OVERVIEW_TILES - 1))
        .collect();
    picks.dedup();
    picks
}

/// The text sent with a look: the moment, the layer, and for the end's look what the second
/// picture is.
pub fn input_text(
    moment: Moment,
    layer: Option<u32>,
    total: Option<u32>,
    overview: usize,
) -> String {
    let when = match moment {
        Moment::FirstLayer => "just after the first layer",
        Moment::Interval => "during the print",
        Moment::LastLayer => "at the last layer",
        Moment::End => "at the end of the print",
    };
    let at = match (layer, total) {
        (Some(layer), Some(total)) => format!(" (layer {layer} of {total})"),
        (Some(layer), None) => format!(" (layer {layer})"),
        _ => String::new(),
    };
    let mut text = format!("Picture 1 \"now\": the printer's camera {when}{at}.");
    if overview >= 2 {
        text.push_str(&format!(
            " Picture 2 \"overview\": {overview} earlier pictures of the same print, left to \
             right and top to bottom, oldest first. Judge the whole print and its end state."
        ));
    }
    text
}

/// Dollars in words: cents under a dollar.
fn money(dollars: f64) -> String {
    let cents = (dollars * 100.0).round();
    if cents < 1.0 {
        "less than 1 cent".to_owned()
    } else if dollars < 1.0 {
        format!("about {cents} cents")
    } else {
        format!("about ${dollars:.2}")
    }
}

/// What one look costs, as the card says it: at most, at Anthropic's list prices of
/// [`PRICES_MONTH`] for an Anthropic model of [`PRICES`]; tokens only for every other.
pub fn cost_sentence(provider: ProviderKind, model: &str) -> String {
    let model_words = plain(model, 64);
    let price = PRICES
        .iter()
        .find(|(name, _, _)| *name == model)
        .filter(|_| provider == ProviderKind::Anthropic);
    let Some((_, input, output)) = price else {
        return format!(
            "Hotend does not know the price of {model_words}: one look sends about {} tokens \
             and receives at most {CHECK_MAX_TOKENS}, paid to {} on your key.",
            INPUT_TOKENS[1],
            provider_name(provider)
        );
    };
    let cap = (INPUT_TOKENS[1] as f64 * input + CHECK_MAX_TOKENS as f64 * output) / 1_000_000.0;
    format!(
        "One look costs at most {}, at Anthropic's list prices of {PRICES_MONTH} for \
         {model_words}, paid to Anthropic on your key.",
        money(cap)
    )
}

#[cfg(test)]
#[path = "camera_check_tests.rs"]
mod tests;
