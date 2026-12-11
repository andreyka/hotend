//! The AI check's rules: which stills get a look, which earlier stills make the end's
//! overview, what text goes with a look, how an answer is read and what a look costs.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::agent::ReviewAnswer;

fn entry(n: usize) -> StillEntry {
    StillEntry {
        sha256: format!("{n:064x}"),
        bytes: 1,
        width: 96,
        height: 54,
        preview_width: 32,
        preview_height: 18,
        moment: Moment::Interval,
        layer: Some(n as u32),
        total_layers: Some(100),
        taken_at_ms: n as i64,
        check: None,
    }
}

#[test]
fn the_last_look_is_kept_for_the_end_and_the_others_go_to_the_first_layer_then_evenly() {
    // Five looks: the first layer, then a quarter, half and three quarters of the layers.
    let total = Some(100);
    assert!(due(Moment::FirstLayer, Some(2), total, 0, 5));
    assert!(!due(Moment::Interval, Some(20), total, 1, 5));
    assert!(due(Moment::Interval, Some(25), total, 1, 5));
    assert!(!due(Moment::Interval, Some(49), total, 2, 5));
    assert!(due(Moment::Interval, Some(50), total, 2, 5));
    assert!(due(Moment::LastLayer, Some(100), total, 3, 5));
    // Four looks done before the end: none but the end's.
    assert!(!due(Moment::LastLayer, Some(100), total, 4, 5));
    assert!(due(Moment::End, Some(100), total, 4, 5));
    assert!(!due(Moment::End, Some(100), total, 5, 5));
    // Three looks: the first layer, half the layers, the end.
    assert!(due(Moment::FirstLayer, Some(2), total, 0, 3));
    assert!(!due(Moment::Interval, Some(40), total, 1, 3));
    assert!(due(Moment::Interval, Some(50), total, 1, 3));
    assert!(!due(Moment::Interval, Some(99), total, 2, 3));
    // A first layer missed (the camera was off then): the next still gets the look.
    assert!(due(Moment::Interval, Some(10), total, 0, 5));
    // Without layer counts only the first layer and the end get one.
    assert!(!due(Moment::Interval, None, None, 1, 10));
    assert!(due(Moment::End, None, None, 1, 10));
}

#[test]
fn the_overview_holds_nine_earlier_stills_evenly_spread_with_the_first_and_last() {
    let few: Vec<StillEntry> = (0..5).map(entry).collect();
    assert_eq!(overview_picks(&few), [0, 1, 2, 3, 4]);
    assert!(
        overview_picks(&few[..1]).is_empty(),
        "one still is no overview"
    );
    let many: Vec<StillEntry> = (0..41).map(entry).collect();
    let picks = overview_picks(&many);
    assert_eq!(picks, [0, 5, 10, 15, 20, 25, 30, 35, 40]);
    let odd: Vec<StillEntry> = (0..12).map(entry).collect();
    let picks = overview_picks(&odd);
    assert_eq!(picks.len(), OVERVIEW_TILES);
    assert_eq!((picks[0], picks[8]), (0, 11));
    assert!(picks.windows(2).all(|pair| pair[0] < pair[1]), "{picks:?}");
}

#[test]
fn the_text_names_the_moment_and_says_what_the_overview_is() {
    assert_eq!(
        input_text(Moment::FirstLayer, Some(2), Some(50), 0),
        "Picture 1 \"now\": the printer's camera just after the first layer (layer 2 of 50)."
    );
    let end = input_text(Moment::End, Some(50), Some(50), 9);
    assert!(end.contains("at the end of the print"), "{end}");
    assert!(end.contains("9 earlier pictures"), "{end}");
    assert!(
        end.contains("left to right and top to bottom, oldest first"),
        "{end}"
    );
    assert!(!input_text(Moment::End, None, None, 1).contains("overview"));
}

#[test]
fn an_answer_is_one_object_of_the_fixed_form_and_its_sentence_is_cleaned_and_clipped() {
    let read = parse_answer(
        r#"{"reading": "problem", "kind": "spaghetti", "sentence": "A tangle of strands\nsits by the part."}"#,
    )
    .unwrap();
    assert_eq!(read.reading, "problem");
    assert_eq!(read.kind, "spaghetti");
    assert_eq!(read.sentence, "A tangle of strands sits by the part.");
    let fenced = "```json\n{\"reading\": \"fine\", \"kind\": \"nothing_wrong\", \"sentence\": \"Looks even.\"}\n```";
    assert_eq!(parse_answer(fenced).unwrap().reading, "fine");
    let long = format!(
        r#"{{"reading": "worth_a_look", "kind": "other", "sentence": "{}"}}"#,
        "x".repeat(400)
    );
    assert!(parse_answer(&long).unwrap().sentence.chars().count() <= SENTENCE_CHARS);
    for bad in [
        r#"{"reading": "fine", "kind": "nothing_wrong", "sentence": "ok", "pause": true}"#,
        r#"{"reading": "terrible", "kind": "other", "sentence": "x"}"#,
        r#"{"reading": "fine", "kind": "fire", "sentence": "x"}"#,
        r#"{"reading": "fine", "kind": "nothing_wrong", "sentence": "   "}"#,
        r#"{"reading": "fine", "kind": "nothing_wrong"}"#,
        "Looks fine to me.",
        r#"[{"reading": "fine"}]"#,
    ] {
        assert!(parse_answer(bad).is_none(), "{bad}");
    }
}

#[test]
fn a_refused_cut_or_failed_answer_gives_no_reading() {
    let answer = |text: Option<&str>, finish: Option<&str>, error: Option<&str>| ReviewAnswer {
        text: text.map(str::to_owned),
        finish_reason: finish.map(str::to_owned),
        usage: serde_json::Value::Null,
        error: error.map(str::to_owned),
        status: None,
        cancelled: false,
    };
    let good = r#"{"reading": "fine", "kind": "nothing_wrong", "sentence": "Even layers."}"#;
    assert_eq!(outcome_of(&answer(Some(good), Some("stop"), None)).0, "ok");
    assert_eq!(
        outcome_of(&answer(Some(good), Some("content_filter"), None)),
        ("refused", None)
    );
    assert_eq!(
        outcome_of(&answer(Some(good), Some("length"), None)),
        ("cut", None)
    );
    assert_eq!(
        outcome_of(&answer(None, None, Some("the provider failed"))),
        ("provider_error", None)
    );
    assert_eq!(
        outcome_of(&answer(Some("hmm"), Some("stop"), None)),
        ("unreadable", None)
    );
}

#[test]
fn the_cost_of_a_look_is_said_in_money_for_a_priced_model_and_in_tokens_otherwise() {
    let (model, _, _) = PRICES[0];
    let priced = cost_sentence(ProviderKind::Anthropic, model);
    assert!(priced.starts_with("One look costs at most "), "{priced}");
    assert!(priced.contains(PRICES_MONTH), "{priced}");
    let unpriced = cost_sentence(ProviderKind::Openai, "some-model");
    assert!(unpriced.contains("does not know the price"), "{unpriced}");
    assert!(
        unpriced.contains(&CHECK_MAX_TOKENS.to_string()),
        "{unpriced}"
    );
}

#[test]
fn the_instructions_ask_for_the_fixed_form_and_never_for_an_action_on_the_print() {
    for reading in READINGS {
        assert!(
            CAMERA_CHECK_PROMPT.contains(&format!("\"{reading}\"")),
            "{reading}"
        );
    }
    for kind in KINDS {
        assert!(
            CAMERA_CHECK_PROMPT.contains(&format!("\"{kind}\"")),
            "{kind}"
        );
    }
    assert!(
        CAMERA_CHECK_PROMPT.contains("never tell the person to stop, pause or change the print")
    );
}
