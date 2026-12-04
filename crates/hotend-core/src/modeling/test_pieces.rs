//! Region test pieces of a version (docs/PROTOCOL.md section 4.1, `TEST_PIECES`): what is
//! offered after a slice of the whole version, and what a test piece's slice says of itself.
//!
//! Guarantees:
//! - A piece is offered only when all four hold: one of the names it tries is a guess the
//!   print list shows (a guessed size, or a question of [`crate::guesses`]); the build cut it
//!   and it passed its checks; it is offered for a current slice of the whole version, from
//!   that slice's own figures; and it is cheap: its volume is at most [`OFFER_SHARE`] of the
//!   volume of the sliced plate's pieces (every copy counted).
//! - The estimate is that share of the slice's filament. The offer names no time: a share of
//!   the whole print's time leaves out what every print takes whatever its size (the start
//!   routine, heating), so it would be too low; the piece's own time is known once it is
//!   sliced.
//! - The first piece in the order the script declared them is offered; the others that would
//!   be are listed.
//! - Nothing here blocks a print: an offer is a choice next to the review, never instead.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::{EngineResult, Plate, TestPiece};

/// The file of a version with its test pieces, in the form of `model.brep`.
pub const TEST_PIECES_BREP: &str = "test_pieces.brep";
/// Their index, in the form of `model.parts.json`.
pub const TEST_PIECES_INDEX: &str = "test_pieces.json";
/// The largest share of the full print's volume a test piece is offered at: a design choice for
/// when a piece is worth offering. A small piece pays the start routine and heating in full, so
/// its share of the time is larger than its share of the volume (in one real slice a piece of
/// 12 % of the volume took 30 % of the time). That is why the offer names no time, and the
/// Print review states the share once the piece is sliced.
pub const OFFER_SHARE: f64 = 0.15;
/// The share of the full print's time above which the Print review of a sliced test piece
/// says how much it takes. A design choice; it stops nothing.
pub const REVIEW_SHARE: f64 = 0.20;

/// A test piece by name, as a person reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestPieceRef {
    /// The region's name in `TEST_PIECES`.
    pub name: String,
    /// The script's label, or the name in words when it has none.
    pub label: String,
    /// The part it is cut from.
    pub part: String,
}

/// The test piece offered next to the review of a slice of the whole version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TestPieceOffer {
    pub piece: TestPieceRef,
    /// The piece's volume over the volume of the sliced plate's pieces.
    pub share: f64,
    /// That share of the slice's filament, grams.
    pub grams: f64,
    /// The other pieces that would be offered, in the order the script declared them.
    #[serde(default)]
    pub others: Vec<TestPieceRef>,
}

/// What the review of a test piece's print job says of the piece.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TestPieceFacts {
    pub piece: TestPieceRef,
    /// The piece's sliced time over the time of the current slice of the whole version;
    /// `None` when there is no such slice.
    #[serde(default)]
    pub share_of_full_time: Option<f64>,
    /// The sentence the review shows when that share is above [`REVIEW_SHARE`].
    #[serde(default)]
    pub note: Option<String>,
}

/// The label of a piece as a person reads it: the script's, else its name in words.
pub fn said_label(piece: &TestPiece) -> String {
    let label = crate::research::plain(&piece.label, crate::engine::TEST_PIECE_LABEL_CHARS);
    if label.is_empty() {
        piece.name.replace('_', " ")
    } else {
        label
    }
}

/// The piece `name` of a version's result, when the build offers it (it passed its checks).
pub fn offered_piece<'a>(result: &'a EngineResult, name: &str) -> Option<&'a TestPiece> {
    result
        .test_pieces
        .iter()
        .find(|piece| piece.ok && piece.name == name)
}

/// [`TestPieceRef`] of a piece.
pub fn piece_ref(piece: &TestPiece) -> TestPieceRef {
    TestPieceRef {
        name: piece.name.clone(),
        label: said_label(piece),
        part: piece.part.clone(),
    }
}

/// The test piece a slice record was made of (its `job.test_piece.name`); `None` for a slice
/// of the whole version.
pub fn sliced_piece(job: &Value) -> Option<&str> {
    job.get("test_piece")?.get("name")?.as_str()
}

/// Whether a piece tries a guess the print list shows, of the guesses `open` that no report of
/// a print proves: a guessed size, or the requirement of one of them (a device's question, a
/// requirement that is a guess). A piece whose tests are all proven tries none.
fn tries_a_guess(open: &[crate::guesses::Guess], piece: &TestPiece) -> bool {
    piece.tests.iter().any(|name| {
        open.iter().any(|guess| {
            guess.name.as_deref() == Some(name.as_str())
                || guess.requirement.as_deref() == Some(name.as_str())
        })
    })
}

/// The share of a piece of the plate `layout`: its volume over the summed volume of the
/// plate's pieces, each copy counted. `None` when the plate's volume is not known.
fn share_of(result: &EngineResult, layout: &Plate, piece: &TestPiece) -> Option<f64> {
    let full: f64 = layout
        .items
        .iter()
        .map(|item| {
            result
                .parts
                .iter()
                .find(|part| part.name == item.part)
                .map_or(0.0, |part| part.volume)
        })
        .sum();
    (full > 0.0 && full.is_finite()).then(|| piece.volume / full)
}

/// The offer next to the review of a current slice of the whole version (module doc):
/// `open` are the version's guesses no report of a print proves
/// ([`crate::outcomes::guesses_with`]), `layout` the sliced plate, `grams` the slice's own
/// filament.
pub fn offer(
    result: &EngineResult,
    open: &[crate::guesses::Guess],
    layout: &Plate,
    grams: f64,
) -> Option<TestPieceOffer> {
    let mut offered = result.test_pieces.iter().filter_map(|piece| {
        if !piece.ok || !tries_a_guess(open, piece) {
            return None;
        }
        let share = share_of(result, layout, piece)?;
        (share <= OFFER_SHARE).then_some((piece, share))
    });
    let (first, share) = offered.next()?;
    Some(TestPieceOffer {
        piece: piece_ref(first),
        share,
        grams: share * grams,
        others: offered.map(|(piece, _)| piece_ref(piece)).collect(),
    })
}

/// What the review of a test piece's job says of it: `time_s` is the piece's sliced time,
/// `full_time_s` that of the current slice of the whole version, when there is one.
pub fn facts(piece: TestPieceRef, time_s: f64, full_time_s: Option<f64>) -> TestPieceFacts {
    let share = full_time_s
        .filter(|full| *full > 0.0 && time_s.is_finite())
        .map(|full| time_s / full);
    let note = share.filter(|share| *share > REVIEW_SHARE).map(|share| {
        format!(
            "The test piece takes {} % of the full print's time.",
            (share * 100.0).round()
        )
    });
    TestPieceFacts {
        piece,
        share_of_full_time: share,
        note,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    /// A version of a case (14 592 mm3, its width guessed) with two pieces.
    fn result(tests: &[&str], volume: f64) -> EngineResult {
        serde_json::from_value(json!({
            "protocol": 0, "op": "build", "status": "ok", "error": null,
            "params": {"cam_w": 60.0, "floor": 2.0},
            "param_specs": {
                "cam_w": {"default": 60.0, "min": 40.0, "max": 80.0, "unit": "mm",
                          "label": "Camera width", "provenance": "guessed"},
                "floor": {"default": 2.0, "min": null, "max": null, "unit": "mm",
                          "label": "Floor", "provenance": "measured"}},
            "parts": [{"name": "case", "volume": 14592.0, "area": 1.0, "mass_estimate_g": null,
                       "bbox": {"min": [0, 0, 0], "max": [1, 1, 1]}, "solids": 1, "faces": 6,
                       "is_valid": true, "is_manifold": true, "color": "#4c78a8"}],
            "test_pieces": [
                {"name": "camera", "piece": "case_camera", "label": "Camera opening",
                 "part": "case", "tests": tests, "volume": volume, "contact_mm2": 900.0,
                 "same_orientation": true, "up": [0, 0, 1], "ok": true, "reason": ""},
                {"name": "port", "piece": "case_port", "label": "", "part": "case",
                 "tests": tests, "volume": 1000.0, "contact_mm2": 50.0,
                 "same_orientation": true, "up": [0, 0, 1], "ok": true, "reason": ""}]
        }))
        .unwrap()
    }

    /// The offer for every guess of the result open (no report of a print proves any).
    fn offer_open(result: &EngineResult, layout: &Plate, grams: f64) -> Option<TestPieceOffer> {
        super::offer(result, &crate::guesses::guesses(result), layout, grams)
    }

    fn plate(copies: usize) -> Plate {
        let item = json!({"name": "case", "part": "case", "copy": 1, "nozzle_id": 1,
                          "quarter_turn": false, "transform": [],
                          "bbox": {"min": [0, 0, 0], "max": [1, 1, 1]}});
        serde_json::from_value(json!({"index": 1, "size": [256, 256],
                                      "items": vec![item; copies]}))
        .unwrap()
    }

    #[test]
    fn a_cheap_piece_that_tries_a_guess_is_offered_with_its_share_of_the_slice() {
        // r = 1459.2 / 14592 = 0.10.
        let offer = offer_open(&result(&["cam_w"], 1459.2), &plate(1), 51.2).unwrap();
        assert_eq!(offer.piece.name, "camera");
        assert_eq!(offer.piece.label, "Camera opening");
        assert!((offer.share - 0.10).abs() < 1e-9);
        assert!((offer.grams - 5.12).abs() < 1e-6);
        // The other piece would be offered too: listed, with its name in words.
        assert_eq!(offer.others.len(), 1);
        assert_eq!(offer.others[0].label, "port");
        // A region whose tests a report of a print has all proven is not offered.
        let proven = result(&["cam_w"], 1459.2);
        assert!(super::offer(&proven, &[], &plate(1), 51.2).is_none());
    }

    #[test]
    fn a_piece_over_the_share_or_without_a_guess_is_not_offered() {
        // r = 0.29: the camera is not offered, the port (r = 0.07) is.
        let offer = offer_open(&result(&["cam_w"], 4300.0), &plate(1), 51.2).unwrap();
        assert_eq!(offer.piece.name, "port");
        assert!(offer.others.is_empty());
        // Two copies on the plate: the share is of both.
        let both = offer_open(&result(&["cam_w"], 4300.0), &plate(2), 51.2).unwrap();
        assert_eq!(both.piece.name, "camera");
        // A measured size is no guess.
        assert!(offer_open(&result(&["floor"], 1459.2), &plate(1), 51.2).is_none());
        // A piece that failed its checks.
        let mut failed = result(&["cam_w"], 1459.2);
        for piece in &mut failed.test_pieces {
            piece.ok = false;
            piece.up = None;
        }
        assert!(offer_open(&failed, &plate(1), 51.2).is_none());
    }

    #[test]
    fn a_question_of_the_guess_list_counts_as_a_guess() {
        let mut with_question = result(&["sample_phone_camera_plateau"], 1459.2);
        assert!(offer_open(&with_question, &plate(1), 51.2).is_none());
        with_question.questions = Some(vec![
            serde_json::from_value(json!({"requirement": "sample_phone_camera_plateau",
                "text": "Sample phone: measure the plateau.", "guessed_params": []}))
            .unwrap(),
        ]);
        assert!(offer_open(&with_question, &plate(1), 51.2).is_some());
    }

    #[test]
    fn the_review_says_when_a_sliced_piece_takes_more_than_a_fifth_of_the_time() {
        let piece = TestPieceRef {
            name: "camera".into(),
            label: "Camera opening".into(),
            part: "case".into(),
        };
        let cheap = facts(piece.clone(), 540.0, Some(5400.0));
        assert_eq!(cheap.note, None);
        let dear = facts(piece.clone(), 1404.0, Some(5400.0));
        assert_eq!(
            dear.note.as_deref(),
            Some("The test piece takes 26 % of the full print's time.")
        );
        assert_eq!(facts(piece, 1404.0, None).note, None);
    }
}
