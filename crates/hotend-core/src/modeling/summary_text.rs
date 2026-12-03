//! The print summary of a sliced version in words, from the one `[verdict]` table of
//! `sentences.toml`: what the sliced files hold, plate by plate.
//!
//! Guarantees:
//! - Print time, filament and layer count are the sliced file's own figures, as the slice
//!   record holds them; nothing here works one out. Time is said in hours and minutes,
//!   rounded only at the minute; filament in metres and grams per slot, at two places.
//! - Layer heights, supports, brim and adhesion level are the plan's, always said as planned;
//!   the proof row says whether the sliced file was held to them.
//! - The rows people read hold no code, slicer key, rule id, path or file hash; each key names
//!   its plate (`plate:<n>:...`), so the keys of every plate differ. The assistant's block
//!   ([`block`]) holds the same rows plus one line of codes per plate, at most
//!   [`super::verdict_text::MAX_BLOCK_BYTES`] bytes.
//! - What people read of a version also has the rows of the guesses a requirement rests on
//!   ([`super::verdict_text::with_guesses`], added where the version's result is at hand);
//!   the assistant's block leaves them out, since its build result lists the questions.

use hotend_settings::PrintPlan;
use hotend_settings::RuleBook;
use hotend_settings::explain::{Catalogue, VerdictPlace as V};
use hotend_settings::model::{Field, ProcessPreset};

use serde::{Deserialize, Serialize};

use super::printability::{Judged, Supports};
use super::verdict_text::{RowKind, VerdictRow, fit};

/// The heading of the assistant's summary block.
pub const SUMMARY_HEADING: &str = "print summary:";

/// Which rows a version's place shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrintRowsKind {
    /// The print verdict, then one row about the slice: none current, or made for other
    /// settings.
    Verdict,
    /// The print summary of the current slices.
    Summary,
}

/// What the core shows of a version in one place (the window's strip, `project show`): the
/// summary while a slice of it is current, otherwise the verdict and the one row about the
/// slice. The window and the command line show the rows as they come, under a title of the
/// kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintRows {
    pub kind: PrintRowsKind,
    pub rows: Vec<VerdictRow>,
}

impl PrintRows {
    /// The rows of a version: `summary` when a slice is current (non-empty); otherwise the
    /// verdict's rows then `slice_row`. `None` when there is neither a summary nor a verdict.
    pub fn compose(
        summary: Vec<VerdictRow>,
        verdict: &[VerdictRow],
        slice_row: Option<VerdictRow>,
    ) -> Option<Self> {
        if !summary.is_empty() {
            return Some(Self {
                kind: PrintRowsKind::Summary,
                rows: summary,
            });
        }
        if verdict.is_empty() {
            return None;
        }
        let mut rows = verdict.to_vec();
        rows.extend(slice_row);
        Some(Self {
            kind: PrintRowsKind::Verdict,
            rows,
        })
    }
}

/// Whether, and how, the sliced file was held to Hotend's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Proof {
    /// The proof passed (`print_settings_proven`).
    Passed,
    /// Sliced by Hotend's stand-in slicer (`fake_slicer`).
    StandIn,
    /// No proof ran.
    NotChecked,
}

impl Proof {
    /// The code the assistant reads.
    pub fn code(self) -> &'static str {
        match self {
            Proof::Passed => "print_settings_proven",
            Proof::StandIn => "fake_slicer",
            Proof::NotChecked => "not_proven",
        }
    }
}

/// What the plan a plate was sliced with decides about layers and adhesion.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    pub first_layer_mm: f64,
    /// The layer height above the first, from the plan's process preset.
    pub layer_mm: Option<f64>,
    pub judged: Judged,
}

impl Planned {
    /// The planned values of a plan that is not blocked; `None` otherwise. A height the plan's
    /// settings leave to the baseline is the baseline's (the rule data's first layer and
    /// preset), as the plan itself and the slicer's proof take it.
    pub fn of(plan: &PrintPlan) -> Option<Self> {
        let settings = plan.settings.as_ref()?;
        let baseline = &RuleBook::builtin().ok()?.data().baseline;
        let first_layer_mm = settings
            .get(Field::FirstLayerHeight)
            .number()
            .unwrap_or(baseline.first_layer_height_mm);
        let preset = settings
            .get(Field::Process)
            .token()
            .and_then(ProcessPreset::from_token)
            .unwrap_or(baseline.preset);
        let layer_mm = Some(preset.layer_height_hundredths() as f64 / 100.0);
        Some(Self {
            first_layer_mm,
            layer_mm,
            judged: super::printability::judged(plan, &[])?,
        })
    }
}

/// The filament one slot uses, as the sliced file states it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlotUse {
    pub slot: u32,
    pub metres: f64,
    pub grams: f64,
}

/// One sliced plate of a version, read from its slice record within bounds.
#[derive(Debug, Clone, PartialEq)]
pub struct SlicedPlate {
    /// The plate of the layout, from 1.
    pub index: u32,
    /// The plate type token the slicer confirmed; `None` when none was chosen.
    pub plate_type: Option<String>,
    pub material_id: String,
    pub family: String,
    pub time_s: f64,
    pub layers: u32,
    pub filament: Vec<SlotUse>,
    pub proof: Proof,
    /// The plan's values; `None` for a slice made without Hotend's settings.
    pub planned: Option<Planned>,
}

/// The print time in hours and minutes, rounded at the minute: "1 h 32 min", "45 min";
/// "less than 1 min" under half a minute.
pub fn duration_words(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round().max(0.0) as u64;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "less than 1 min".to_owned(),
        (0, rest) => format!("{rest} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, rest) => format!("{hours} h {rest} min"),
    }
}

/// The rows people read of a sliced version: for each plate of the layout (`count`), its
/// summary when it is in `plates`, otherwise one row saying it has no slice for the current
/// layout and settings. `None` when the catalogue cannot be read.
pub fn rows(plates: &[SlicedPlate], count: u32) -> Option<Vec<VerdictRow>> {
    let book = RuleBook::builtin().ok()?;
    let catalogue = book.catalogue();
    let mut out = Vec::new();
    for index in 1..=count {
        match plates.iter().find(|plate| plate.index == index) {
            Some(plate) => out.extend(plate_rows(catalogue, plate, count)?),
            None => out.push(VerdictRow {
                key: format!("plate:{index}:not_sliced"),
                kind: RowKind::Question,
                text: catalogue
                    .verdict(
                        "row.summary.not_sliced",
                        &[
                            ("index", V::Whole(i64::from(index))),
                            ("count", V::Whole(i64::from(count))),
                        ],
                    )
                    .ok()?,
            }),
        }
    }
    Some(out)
}

/// The assistant's block of a sliced version: [`SUMMARY_HEADING`], then for each sliced
/// plate its rows and one line of codes (plate and material tokens, the proof's code and the
/// plan's rule ids); at most `MAX_BLOCK_BYTES` bytes, cut at a whole plate.
pub fn block(plates: &[SlicedPlate], count: u32) -> Option<String> {
    let book = RuleBook::builtin().ok()?;
    let catalogue = book.catalogue();
    let mut groups = Vec::new();
    for plate in plates {
        let mut lines: Vec<String> = plate_rows(catalogue, plate, count)?
            .into_iter()
            .map(|row| row.text)
            .collect();
        let rules = plate
            .planned
            .as_ref()
            .map(|planned| planned.judged.rules.join(", "))
            .unwrap_or_else(|| "none".to_owned());
        lines.push(
            catalogue
                .verdict(
                    "summary.codes",
                    &[
                        ("index", V::Whole(i64::from(plate.index))),
                        (
                            "plate",
                            V::Text(plate.plate_type.as_deref().unwrap_or("none")),
                        ),
                        ("material", V::Text(&plate.material_id)),
                        ("family", V::Text(&plate.family)),
                        ("proof", V::Text(plate.proof.code())),
                        ("rules", V::Text(&rules)),
                    ],
                )
                .ok()?,
        );
        groups.push(lines);
    }
    fit(SUMMARY_HEADING, Vec::new(), groups, "summary.more_plates")
}

/// The row under the verdict's rows while no slice of the version is current: none was made,
/// or the layout or the plan moved on since.
pub fn no_slice_row() -> Option<VerdictRow> {
    let book = RuleBook::builtin().ok()?;
    Some(VerdictRow {
        key: "no_slice".to_owned(),
        kind: RowKind::Fact,
        text: book.catalogue().verdict("row.no_slice", &[]).ok()?,
    })
}

/// The row under the verdict's rows while the last slice was made for other settings than
/// the current ones (or does not say what it was made for). No number is shown.
pub fn slice_other_settings_row() -> Option<VerdictRow> {
    let book = RuleBook::builtin().ok()?;
    Some(VerdictRow {
        key: "slice_other_settings".to_owned(),
        kind: RowKind::Question,
        text: book
            .catalogue()
            .verdict("row.slice_other_settings", &[])
            .ok()?,
    })
}

/// The rows of one sliced plate.
fn plate_rows(catalogue: &Catalogue, plate: &SlicedPlate, count: u32) -> Option<Vec<VerdictRow>> {
    let say = |id: &str, places: &[(&'static str, V<'_>)]| catalogue.verdict(id, places).ok();
    let key = |name: &str| format!("plate:{}:{name}", plate.index);
    let row = |name: &str, kind: RowKind, text: String| VerdictRow {
        key: key(name),
        kind,
        text,
    };
    let index = V::Whole(i64::from(plate.index));
    let count = V::Whole(i64::from(count));
    let material = catalogue
        .material_word(&plate.material_id)
        .unwrap_or(&plate.family);
    let mut out = Vec::new();
    let what = match plate.plate_type.as_deref() {
        Some(token) => {
            let word = catalogue.plate_word(token).ok()?;
            say(
                "row.summary.what",
                &[
                    ("index", index),
                    ("count", count),
                    ("plate", V::Text(word)),
                    ("material", V::Text(material)),
                ],
            )?
        }
        None => say(
            "row.summary.what_no_plate",
            &[
                ("index", index),
                ("count", count),
                ("material", V::Text(material)),
            ],
        )?,
    };
    // What the plate holds and the slicer's own figures are plain facts; what was stood in
    // for or not checked stays a question.
    out.push(row("what", RowKind::Fact, what));
    let time = duration_words(plate.time_s);
    out.push(if plate.proof == Proof::StandIn {
        row(
            "time",
            RowKind::Question,
            say("row.summary.time_stand_in", &[("time", V::Text(&time))])?,
        )
    } else {
        row(
            "time",
            RowKind::Fact,
            say("row.summary.time", &[("time", V::Text(&time))])?,
        )
    });
    for slot in &plate.filament {
        out.push(row(
            &format!("filament:{}", slot.slot),
            RowKind::Fact,
            say(
                "row.summary.filament",
                &[
                    ("slot", V::Whole(i64::from(slot.slot))),
                    ("metres", V::Number(slot.metres)),
                    ("grams", V::Number(slot.grams)),
                ],
            )?,
        ));
    }
    let layers = V::Whole(i64::from(plate.layers));
    let planned = plate.planned.as_ref();
    let layers_text =
        match planned.and_then(|planned| Some((planned.first_layer_mm, planned.layer_mm?))) {
            Some((first, height)) => say(
                "row.summary.layers_planned",
                &[
                    ("count", layers),
                    ("first", V::Number(first)),
                    ("height", V::Number(height)),
                ],
            )?,
            None => say("row.summary.layers", &[("count", layers)])?,
        };
    out.push(row("layers", RowKind::Fact, layers_text));
    if let Some(planned) = planned {
        let judged = &planned.judged;
        let supports = say(
            match judged.supports {
                Supports::Off => "supports.off",
                Supports::Offered => "supports.offered",
                Supports::Needed => "supports.needed",
            },
            &[],
        )?;
        let brim = match judged.brim.kind.as_str() {
            "outer" | "inner" | "outer_and_inner" if judged.brim.width_mm > 0.0 => say(
                &format!("brim.{}", judged.brim.kind),
                &[("width", V::Number(judged.brim.width_mm))],
            )?,
            _ => say("brim.none", &[])?,
        };
        out.push(row(
            "adhesion",
            RowKind::Fact,
            say(
                "row.summary.adhesion",
                &[
                    ("supports", V::Text(&supports)),
                    ("brim", V::Text(&brim)),
                    ("level", V::Whole(judged.level)),
                ],
            )?,
        ));
    }
    out.push(match plate.proof {
        Proof::Passed => row("proof", RowKind::Fact, say("row.summary.proven", &[])?),
        Proof::StandIn => row(
            "proof",
            RowKind::Question,
            say("row.summary.stand_in", &[])?,
        ),
        Proof::NotChecked => row(
            "proof",
            RowKind::Question,
            say("row.summary.not_checked", &[])?,
        ),
    });
    Some(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::modeling::printability::Brim;

    pub(crate) fn plate(index: u32, proof: Proof) -> SlicedPlate {
        SlicedPlate {
            index,
            plate_type: Some("textured-pei".into()),
            material_id: "pla-generic".into(),
            family: "PLA".into(),
            time_s: 5522.0,
            layers: 64,
            filament: vec![SlotUse {
                slot: 1,
                metres: 3.42155,
                grams: 10.31,
            }],
            proof,
            planned: Some(Planned {
                first_layer_mm: 0.2,
                layer_mm: Some(0.2),
                judged: Judged {
                    supports: Supports::Off,
                    bridges_mm: None,
                    brim: Brim {
                        kind: "outer".into(),
                        width_mm: 5.0,
                    },
                    level: 1,
                    rules: vec!["SUP-1".into(), "AD-3".into(), "LVL-1".into()],
                },
            }),
        }
    }

    #[test]
    fn time_is_said_in_hours_and_minutes_rounded_at_the_minute() {
        assert_eq!(duration_words(5522.0), "1 h 32 min");
        assert_eq!(duration_words(5490.0), "1 h 32 min");
        assert_eq!(duration_words(5489.0), "1 h 31 min");
        assert_eq!(duration_words(2700.0), "45 min");
        assert_eq!(duration_words(7200.0), "2 h");
        assert_eq!(duration_words(29.0), "less than 1 min");
        assert_eq!(duration_words(31.0), "1 min");
    }

    #[test]
    fn a_proven_plate_says_its_figures_and_the_plan_as_planned() {
        let rows = rows(&[plate(1, Proof::Passed)], 1).unwrap();
        let text: Vec<(&str, &str)> = rows
            .iter()
            .map(|row| (row.key.as_str(), row.text.as_str()))
            .collect();
        assert_eq!(
            text,
            [
                (
                    "plate:1:what",
                    "Plate 1 of 1: on the Textured PEI plate, in Generic PLA."
                ),
                (
                    "plate:1:time",
                    "Print time 1 h 32 min, the slicer's own figure for the sliced file."
                ),
                (
                    "plate:1:filament:1",
                    "Filament from slot 1: 3.42 m, 10.31 g, as the sliced file states."
                ),
                (
                    "plate:1:layers",
                    "64 layers in the sliced file. As planned, the first layer is 0.2 mm high \
                     and the others 0.2 mm."
                ),
                (
                    "plate:1:adhesion",
                    "As planned: supports off, an outer brim of 5 mm, adhesion level 1."
                ),
                (
                    "plate:1:proof",
                    "The proof passed: the sliced file states every print setting Hotend asked \
                     for, the first layer and the brim included."
                ),
            ]
        );
    }

    #[test]
    fn without_a_proof_the_plan_is_said_as_planned_and_not_checked() {
        let rows = rows(&[plate(1, Proof::NotChecked)], 1).unwrap();
        let proof = rows.last().unwrap();
        assert_eq!(proof.kind, RowKind::Question);
        assert!(proof.text.starts_with("Not checked"), "{proof:?}");
        let stand_in = rows_of(Proof::StandIn);
        assert!(stand_in[1].text.contains("stand-in"), "{stand_in:?}");
        assert!(stand_in.last().unwrap().text.contains("stand-in"));
        // No plan: no heights and no adhesion row.
        let mut bare = plate(1, Proof::StandIn);
        bare.planned = None;
        let rows = super::rows(&[bare], 1).unwrap();
        assert_eq!(rows[3].text, "64 layers in the sliced file.");
        assert!(!rows.iter().any(|row| row.key.ends_with(":adhesion")));
    }

    fn rows_of(proof: Proof) -> Vec<VerdictRow> {
        rows(&[plate(1, proof)], 1).unwrap()
    }

    /// The kind of every summary row, by its key: the plate, the slicer's own figures, the
    /// plan as planned and a passed proof are facts; what a stand-in gave or nothing checked
    /// stays a question.
    #[test]
    fn every_summary_row_has_the_kind_of_its_sentence() {
        use RowKind::{Fact, Question};
        let kinds = |rows: Vec<VerdictRow>| -> Vec<(String, RowKind)> {
            rows.into_iter().map(|row| (row.key, row.kind)).collect()
        };
        let want = |pairs: &[(&str, RowKind)]| -> Vec<(String, RowKind)> {
            pairs
                .iter()
                .map(|(key, kind)| ((*key).to_owned(), *kind))
                .collect()
        };
        assert_eq!(
            kinds(rows_of(Proof::Passed)),
            want(&[
                ("plate:1:what", Fact),
                ("plate:1:time", Fact),
                ("plate:1:filament:1", Fact),
                ("plate:1:layers", Fact),
                ("plate:1:adhesion", Fact),
                ("plate:1:proof", Fact),
            ])
        );
        assert_eq!(
            kinds(rows_of(Proof::NotChecked)).last().unwrap(),
            &("plate:1:proof".to_owned(), Question)
        );
        let stand_in = kinds(rows_of(Proof::StandIn));
        assert_eq!(stand_in[1], ("plate:1:time".to_owned(), Question));
        assert_eq!(
            stand_in.last().unwrap(),
            &("plate:1:proof".to_owned(), Question)
        );
        // No plate chosen, no plan (row.summary.what_no_plate, row.summary.layers).
        let mut bare = plate(1, Proof::Passed);
        bare.plate_type = None;
        bare.planned = None;
        let bare = kinds(rows(&[bare], 2).unwrap());
        assert_eq!(
            bare,
            want(&[
                ("plate:1:what", Fact),
                ("plate:1:time", Fact),
                ("plate:1:filament:1", Fact),
                ("plate:1:layers", Fact),
                ("plate:1:proof", Fact),
                ("plate:2:not_sliced", Question),
            ])
        );
        assert_eq!(no_slice_row().unwrap().kind, Fact);
        assert_eq!(slice_other_settings_row().unwrap().kind, Question);
    }

    #[test]
    fn the_keys_of_every_plate_differ_and_an_unsliced_plate_says_so() {
        let mut two = plate(2, Proof::Passed);
        two.filament.push(SlotUse {
            slot: 2,
            metres: 1.0,
            grams: 3.0,
        });
        let rows = rows(&[plate(1, Proof::Passed), two], 3).unwrap();
        let mut keys: Vec<&str> = rows.iter().map(|row| row.key.as_str()).collect();
        let all = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), all, "{rows:?}");
        let last = rows.last().unwrap();
        assert_eq!(last.key, "plate:3:not_sliced");
        assert_eq!(
            last.text,
            "Plate 3 of 3 has no slice for the current layout and settings."
        );
    }

    #[test]
    fn the_rows_hold_no_code_and_the_material_falls_back_to_its_family() {
        let mut other = plate(1, Proof::Passed);
        other.material_id = "pla-unknown".into();
        for rows in [rows_of(Proof::Passed), rows(&[other], 1).unwrap()] {
            for row in &rows {
                assert_eq!(
                    crate::modeling::verdict_text::tests::machine_token(&row.text, &[]),
                    None,
                    "{row:?}"
                );
                assert_eq!(
                    crate::modeling::verdict_text::tests::says_never(&row.text),
                    None,
                    "{row:?}"
                );
            }
        }
        let mut other = plate(1, Proof::Passed);
        other.material_id = "pla-unknown".into();
        assert_eq!(
            super::rows(&[other], 1).unwrap()[0].text,
            "Plate 1 of 1: on the Textured PEI plate, in PLA."
        );
    }

    #[test]
    fn the_block_holds_the_rows_and_codes_and_its_byte_limit() {
        let text = block(&[plate(1, Proof::Passed)], 1).unwrap();
        assert!(text.starts_with("print summary:\nPlate 1 of 1: on the Textured PEI plate"));
        assert!(text.contains(
            "Plate 1 codes: plate textured-pei, material pla-generic (PLA), proof \
             print_settings_proven, rules SUP-1, AD-3, LVL-1."
        ));
        // Many plates: cut at a whole plate, the rest counted, within the limit.
        let many: Vec<SlicedPlate> = (1..=40).map(|index| plate(index, Proof::Passed)).collect();
        let text = block(&many, 40).unwrap();
        assert!(text.len() <= crate::modeling::verdict_text::MAX_BLOCK_BYTES);
        let shown = text
            .lines()
            .filter(|line| line.contains(" codes: "))
            .count();
        assert!(shown > 0);
        assert_eq!(
            text.lines().last().unwrap(),
            format!("And {} more plates.", 40 - shown)
        );
        // A material word as long as a word may be, on every plate: still within the limit.
        let mut long = plate(1, Proof::Passed);
        long.material_id = "m".repeat(40);
        long.family = "f".repeat(40);
        long.filament = (1..=16)
            .map(|slot| SlotUse {
                slot,
                metres: 99999.99,
                grams: 99999.99,
            })
            .collect();
        let text = block(&[long], 1).unwrap();
        assert!(
            text.len() <= crate::modeling::verdict_text::MAX_BLOCK_BYTES,
            "{}",
            text.len()
        );
    }
}
