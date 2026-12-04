//! The print verdict of a build, from the orient stage the build ran.
//!
//! Guarantees:
//! - The plate verdict is the plan on the facts of every piece, and nothing else. With a plate
//!   chosen it is that plate's plan, blocked or not: the plan `plan show` gives for a
//!   preparation that lays every piece on one plate. Only with none chosen is a plate assumed:
//!   the first that gives a plan, in the one order [`PlanBasis::first_unblocked`] walks.
//! - A part line is the plan of that part's own pieces alone, on the plate verdict's plate
//!   type. It explains; it never decides anything for the plate.
//! - Nothing is laid out and no plan record is written; the verdict is kept beside its
//!   version (`printability.json`) with what it was made for ([`MadeFor`]), and shown only
//!   while the settings still give that. No store change.
//! - No free text from outside: codes, part names the engine result already checked, numbers,
//!   rule ids, and the plan's own block sentences (catalogue text, bounded).

use hotend_settings::PrintPlan;
use hotend_settings::facts::{PieceFacts, PlateFacts, RegionKind};
use hotend_settings::model::{Envelope, Field, PlateType, Value as Setting};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ModelingError;
use super::plan::{ComputedPlan, FirstPlan, PLATE_TYPES_TRIED, PlanBasis};
use crate::engine::Orientation;
use crate::gateway::SettingRefusal;
use crate::util::is_model_name;

/// Whether the parts were judged, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictStatus {
    /// The plate has a plan.
    Planned,
    /// The plate's plan is blocked: `blocked` says by what.
    Blocked,
    /// No plan was worked out: the orient stage did not run, or its facts were refused.
    NotJudged,
}

/// What the plan does about supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Supports {
    /// Off, and the plan allows no other value.
    Off,
    /// Off, and the plan allows them on.
    Offered,
    /// On.
    Needed,
}

/// The brim of a plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Brim {
    /// `none`, `outer`, `inner` or `outer_and_inner`.
    pub kind: String,
    pub width_mm: f64,
}

/// What one plan decides that the maker reads in a verdict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Judged {
    pub supports: Supports,
    /// The longest bridge among the pieces, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bridges_mm: Option<f64>,
    pub brim: Brim,
    /// The adhesion level, 0 to 2.
    pub level: i64,
    /// The rules behind supports, brim and level, in that order, each once.
    pub rules: Vec<String>,
}

/// The code of a blocked plan, the plan's own sentence for the block (what `plan show` says),
/// and the part it is about: set only when the parts differ on the block (at least one part's
/// own plan is not blocked with that code), as the first part whose own plan carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blocked {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    #[serde(default)]
    pub sentence: String,
}

/// What blocks a part's own plan: the code and the plan's sentence for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartBlocked {
    pub code: String,
    pub sentence: String,
}

/// What a verdict was made for: everything of the settings its plan basis reads, the proven
/// baseline it used and the revisions of the data files the plan and the dry run read. One
/// function ([`super::Modeler::made_for`]) gives it when the verdict is made and when it is
/// shown; a stored verdict is shown only while the two are equal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MadeFor {
    pub printer_id: String,
    pub material_id: String,
    /// The plate chosen in the settings; `None` when none is chosen.
    pub plate_type: Option<String>,
    pub nozzle_diameter_mm: f64,
    pub nozzle_size_set: bool,
    pub spool_slot: String,
    pub spool_colour: String,
    pub spool_colour_set: bool,
    pub spool_silk: bool,
    /// The proven baseline used: its printer, plate, material and when it was recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub baseline: Option<BaselineId>,
    /// The floor of the sticking level the print history gave; absent without one (and in
    /// what was made before history was an input).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<super::plan::HistoryRecord>,
    /// The revisions of every data file the plan and the dry run read, by name:
    /// `print_rules`, `print_cards`, `intents`, `sentences`, `printer_data`, and the dry run's
    /// as the core is configured (`keymap`, `VerdictOptions::data_revisions`).
    #[serde(default)]
    pub revisions: std::collections::BTreeMap<String, String>,
}

/// Which proven baseline a verdict used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineId {
    pub printer_id: String,
    pub plate_type: String,
    pub material_id: String,
    pub printed_on: String,
    pub recorded_at_ms: i64,
}

impl MadeFor {
    /// What a plan basis is made for (its facts aside), with the data revisions given.
    /// [`super::Modeler::made_for`] is the one caller: it gives the key at build and at show
    /// time.
    pub(crate) fn of(
        basis: &PlanBasis,
        revisions: std::collections::BTreeMap<String, String>,
    ) -> Self {
        Self {
            printer_id: basis.printer_id.clone(),
            material_id: basis.material_id.clone(),
            plate_type: basis.plate_type.clone(),
            nozzle_diameter_mm: basis.nozzle_diameter_mm,
            nozzle_size_set: basis.nozzle_size_set,
            spool_slot: basis.spool_slot.clone(),
            spool_colour: basis.spool_colour.clone(),
            spool_colour_set: basis.spool_colour_set,
            spool_silk: basis.spool_silk,
            baseline: basis.baseline.as_ref().map(|baseline| BaselineId {
                printer_id: baseline.printer_id.clone(),
                plate_type: baseline.plate_type.clone(),
                material_id: baseline.material_id.clone(),
                printed_on: baseline.printed_on.clone(),
                recorded_at_ms: baseline.recorded_at_ms,
            }),
            history: basis.history.clone(),
            revisions,
        }
    }
}

/// The line of one part: its own pieces planned alone. Explanation only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartLine {
    pub part: String,
    pub copies: u32,
    /// What blocks the part's own plan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<PartBlocked>,
    /// What the part's own plan decides; absent when it is blocked, and for every part
    /// while the plate's plan is blocked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub judged: Option<Judged>,
}

/// Whether the plan's settings were held against the slicer's measured settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum SlicerCheck {
    /// Checked against the installed slicer's profiles without slicing: every setting a real
    /// slice of this plan refuses, as code and slicer key, in order (empty: none).
    Checked { refused: Vec<SettingRefusal> },
    /// Not checked (no slicer installed into the core, or its answer is not in yet).
    NotChecked,
}

/// The print verdict of a build (`BuildReport::printability`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Printability {
    pub status: VerdictStatus,
    /// The plate type the plan is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plate_type: Option<String>,
    /// The plate type was not chosen in the settings (or gives no plan) and was taken as
    /// the first that gives one.
    pub assumed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<Blocked>,
    /// What the plate's plan decides; set exactly when `status` is `planned`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plate: Option<Judged>,
    pub parts: Vec<PartLine>,
    pub slicer_check: SlicerCheck,
    /// When the plan on `plate_type` is blocked, or the slicer's check finds keys never
    /// measured, the first other plate type (in the order of [`PLATE_TYPES_TRIED`]) whose
    /// plan is not blocked and, where the slicer's settings could be checked, has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub works_on: Option<String>,
    /// What the verdict was made for; absent for a verdict not judged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_for: Option<MadeFor>,
    /// The SHA-256 of the plate's plan, in memory only (never serialized): the equality test
    /// holds it against the hash of `plan show`.
    #[serde(skip)]
    pub plan_sha256: Option<String>,
}

impl Printability {
    /// The verdict of a build whose orient stage did not run or gave nothing to plan.
    pub fn not_judged() -> Self {
        Self {
            status: VerdictStatus::NotJudged,
            plate_type: None,
            assumed: false,
            blocked: None,
            plate: None,
            parts: Vec::new(),
            slicer_check: SlicerCheck::NotChecked,
            works_on: None,
            made_for: None,
            plan_sha256: None,
        }
    }

    /// Whether a verdict read back stays within what a build writes: block sentences of at
    /// most [`MAX_BLOCK_SENTENCE`] bytes, plain codes, part names that are model names, known
    /// plate types, at most as many parts as a result holds and as many refusals as a verdict
    /// keeps, each plain.
    pub fn within_bounds(&self) -> bool {
        let code = |text: &str| {
            !text.is_empty()
                && text.len() <= 64
                && text
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        let plate = |token: &Option<String>| {
            token
                .as_deref()
                .is_none_or(|token| PlateType::from_token(token).is_some())
        };
        let plate_block = self.blocked.as_ref().is_none_or(|blocked| {
            code(&blocked.code)
                && blocked.sentence.len() <= MAX_BLOCK_SENTENCE
                && blocked.part.as_deref().is_none_or(is_model_name)
        });
        let parts = self.parts.len() <= crate::engine::MAX_PARTS
            && self.parts.iter().all(|line| {
                is_model_name(&line.part)
                    && line.blocked.as_ref().is_none_or(|blocked| {
                        code(&blocked.code) && blocked.sentence.len() <= MAX_BLOCK_SENTENCE
                    })
            });
        let refusals = match &self.slicer_check {
            SlicerCheck::Checked { refused } => SettingRefusal::all_kept(refused),
            SlicerCheck::NotChecked => true,
        };
        plate_block && parts && refusals && plate(&self.plate_type) && plate(&self.works_on)
    }
}

/// The other plate types than `plate_type`, in the order of [`PLATE_TYPES_TRIED`], with
/// their plans when not blocked.
pub(crate) fn other_plates(
    basis: &PlanBasis,
    plate_type: Option<PlateType>,
) -> Result<Vec<(PlateType, ComputedPlan)>, ModelingError> {
    let mut out = Vec::new();
    for other in PLATE_TYPES_TRIED {
        if Some(other) == plate_type {
            continue;
        }
        let computed = basis.plan_on(Some(other))?;
        if computed.plan.blocked.is_none() {
            out.push((other, computed));
        }
    }
    Ok(out)
}

/// The verdict with the plate's plan it was made from (the plan is for tests and timing).
#[derive(Debug)]
pub struct Verdict {
    pub printability: Printability,
    /// The plate's plan; `None` when the parts were not judged.
    pub computed: Option<ComputedPlan>,
}

/// Works the verdict out from the orient stage's `orientations` and whole-plate `facts`,
/// on `basis` (the basis of those facts under the current settings).
pub fn judge(basis: &PlanBasis, orientations: &[Orientation]) -> Result<Verdict, ModelingError> {
    let not_judged = || Verdict {
        printability: Printability::not_judged(),
        computed: None,
    };
    let pieces: usize = orientations.iter().map(|o| o.copies as usize).sum();
    if orientations.is_empty()
        || pieces != basis.pieces
        || orientations.iter().any(|o| !is_model_name(&o.part))
    {
        return Ok(not_judged());
    }
    let (plate_type, assumed, computed) = match basis.chosen_plate_type() {
        // A plate chosen: its own plan and nothing else, blocked or not, as `plan show`.
        Some(chosen) => {
            let computed = basis.plan_on(Some(chosen))?;
            if computed
                .plan
                .blocked
                .as_ref()
                .is_some_and(|blocked| blocked.code == "facts_invalid")
            {
                return Ok(not_judged());
            }
            (Some(chosen), false, computed)
        }
        // None chosen: the first plate that plans is assumed.
        None => match basis.first_unblocked()? {
            FirstPlan::Planned {
                plate_type,
                computed,
                ..
            } => (plate_type, true, *computed),
            FirstPlan::FactsInvalid => return Ok(not_judged()),
            // Blocked whatever the plate: the first tried names what blocks every plate.
            FirstPlan::AllBlocked => {
                let plate_type = Some(PLATE_TYPES_TRIED[0]);
                (plate_type, true, basis.plan_on(plate_type)?)
            }
        },
    };
    let Ok(whole) = PlateFacts::from_value(basis.facts.clone()) else {
        return Ok(not_judged());
    };
    // Facts that hold another number of pieces than the orientations' copies are not judged
    // (never sliced past their end).
    if whole.pieces().len() != pieces {
        return Ok(not_judged());
    }
    let plate_blocked = computed.plan.blocked.as_ref().map(block_of);
    let mut parts = Vec::with_capacity(orientations.len());
    let mut start = 0usize;
    for orientation in orientations {
        let count = orientation.copies as usize;
        let own: Vec<PieceFacts> = whole.pieces()[start..start + count].to_vec();
        start += count;
        let alone = part_plan(basis, &whole, own.clone(), count, plate_type)?;
        let blocked = alone.blocked.as_ref().map(block_of);
        let judged = match (&plate_blocked, &blocked) {
            (None, None) => judged(&alone, &own),
            _ => None,
        };
        parts.push(PartLine {
            part: orientation.part.clone(),
            copies: orientation.copies,
            blocked,
            judged,
        });
    }
    // A part is named only when the parts differ on the block: at least one other part's own
    // plan is not blocked with that code. Then the first part that carries it is named.
    let blocked = plate_blocked.map(|block| {
        let carries = |line: &PartLine| {
            line.blocked.as_ref().map(|b| b.code.as_str()) == Some(block.code.as_str())
        };
        let part = if parts.iter().any(|line| !carries(line)) {
            parts
                .iter()
                .find(|line| carries(line))
                .map(|line| line.part.clone())
        } else {
            None
        };
        Blocked {
            part,
            code: block.code,
            sentence: block.sentence,
        }
    });
    // A plate chosen and blocked: the first other plate whose plan is not.
    let works_on = if blocked.is_some() && !assumed {
        other_plates(basis, plate_type)?
            .first()
            .map(|(other, _)| other.as_str().to_owned())
    } else {
        None
    };
    let printability = Printability {
        status: if blocked.is_some() {
            VerdictStatus::Blocked
        } else {
            VerdictStatus::Planned
        },
        works_on,
        plate_type: plate_type.map(|p| p.as_str().to_owned()),
        assumed,
        plate: if blocked.is_none() {
            judged(&computed.plan, whole.pieces())
        } else {
            None
        },
        blocked,
        parts,
        slicer_check: SlicerCheck::NotChecked,
        // Set by the Modeler ([`super::Modeler::made_for`]), the one function of the key.
        made_for: None,
        plan_sha256: Some(computed.sha256.clone()),
    };
    Ok(Verdict {
        printability,
        computed: Some(computed),
    })
}

/// The most bytes of a block sentence a verdict keeps, its cut marker included (the plan's own
/// sentences are far shorter). A stored verdict with a longer one is not read back.
pub(crate) const MAX_BLOCK_SENTENCE: usize = 1000;

/// A plan's block: its code and its own sentence, bounded.
fn block_of(notice: &hotend_settings::model::Notice) -> PartBlocked {
    PartBlocked {
        code: notice.code.to_owned(),
        sentence: bounded_sentence(&notice.sentence),
    }
}

/// `text` within [`MAX_BLOCK_SENTENCE`] bytes, cut at a character boundary with the marker of
/// [`crate::util::truncate`] when it is longer.
fn bounded_sentence(text: &str) -> String {
    const MARKER: &str = "… [truncated]";
    if text.len() <= MAX_BLOCK_SENTENCE {
        return text.to_owned();
    }
    crate::util::truncate(text, MAX_BLOCK_SENTENCE - MARKER.len())
}

/// The plan of some pieces alone, on `plate_type`.
fn part_plan(
    basis: &PlanBasis,
    whole: &PlateFacts,
    pieces: Vec<PieceFacts>,
    count: usize,
    plate_type: Option<PlateType>,
) -> Result<PrintPlan, ModelingError> {
    let facts = PlateFacts::new(whole.family(), pieces)
        .ok()
        .and_then(|facts| serde_json::to_value(facts).ok())
        .unwrap_or(Value::Null);
    let alone = PlanBasis {
        facts,
        pieces: count,
        ..basis.clone()
    };
    Ok(alone.plan_on(plate_type)?.plan)
}

/// What a plan that is not blocked decides, read from its decisions.
pub(crate) fn judged(plan: &PrintPlan, pieces: &[PieceFacts]) -> Option<Judged> {
    if plan.blocked.is_some() {
        return None;
    }
    let supports = plan.decision(Field::SupportsEnabled)?;
    let kind = plan.decision(Field::BrimKind)?;
    let width = plan.decision(Field::BrimWidth)?;
    let level = plan.decision(Field::Level)?;
    let on = supports.value.flag() == Some(true);
    let may_be_on = match &supports.envelope {
        Envelope::Set { allowed } => allowed.iter().any(|v| v.flag() == Some(true)),
        Envelope::Range { .. } | Envelope::Locked { .. } => false,
    };
    let mut rules: Vec<String> = Vec::new();
    for decision in [supports, kind, level] {
        let rule = decision.rule.as_str().to_owned();
        if !rules.contains(&rule) {
            rules.push(rule);
        }
    }
    Some(Judged {
        supports: if on {
            Supports::Needed
        } else if may_be_on {
            Supports::Offered
        } else {
            Supports::Off
        },
        bridges_mm: longest_bridge(pieces),
        brim: Brim {
            kind: kind.value.token().unwrap_or("none").to_owned(),
            width_mm: number(&width.value),
        },
        level: level.value.whole().unwrap_or(0),
        rules,
    })
}

fn number(value: &Setting) -> f64 {
    match value {
        Setting::Whole(whole) => *whole as f64,
        Setting::Decimal(decimal) => *decimal,
        _ => 0.0,
    }
}

/// The longest bridge span among the pieces' overhang regions.
fn longest_bridge(pieces: &[PieceFacts]) -> Option<f64> {
    pieces
        .iter()
        .flat_map(|piece| piece.overhang_regions.iter().flatten())
        .filter(|region| region.kind == RegionKind::Bridge)
        .filter_map(|region| region.span_mm)
        .reduce(f64::max)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::settings::Settings;
    use serde_json::json;

    #[test]
    fn the_verdict_serialises_codes_and_numbers_and_never_its_hash() {
        let mut verdict = Printability::not_judged();
        verdict.plan_sha256 = Some("ab".repeat(32));
        assert_eq!(
            serde_json::to_value(&verdict).unwrap(),
            json!({"status": "not_judged", "assumed": false, "parts": [],
                   "slicer_check": {"state": "not_checked"}})
        );
        let checked = SlicerCheck::Checked {
            refused: vec![SettingRefusal {
                code: "setting_key_missing".into(),
                key: "outer_wall_speed".into(),
                setting: "outer wall speed limit of 100 mm/s".into(),
            }],
        };
        assert_eq!(
            serde_json::to_value(&checked).unwrap(),
            json!({"state": "checked",
                   "refused": [{"code": "setting_key_missing", "key": "outer_wall_speed",
                                "setting": "outer wall speed limit of 100 mm/s"}]})
        );
        for (supports, token) in [
            (Supports::Off, "off"),
            (Supports::Offered, "offered"),
            (Supports::Needed, "needed"),
        ] {
            assert_eq!(serde_json::to_value(supports).unwrap(), json!(token));
        }
    }

    #[test]
    fn without_orientations_or_with_another_piece_count_nothing_is_judged() {
        let basis = PlanBasis::new(&Settings::default(), Value::Null, 1);
        let verdict = judge(&basis, &[]).unwrap();
        assert_eq!(verdict.printability, Printability::not_judged());
        assert!(verdict.computed.is_none());
    }

    fn piece() -> PieceFacts {
        PieceFacts {
            contact_mm2: 400.0,
            contact_perimeter_mm: 80.0,
            strip_width_mm: 10.0,
            contact_span_mm: 20.0,
            height_mm: 10.0,
            slenderness: 0.5,
            overhang_mm2: 0.0,
            fit_overhang_mm2: 0.0,
            overhang_over_part_mm2: 0.0,
            overhang_regions: Some(Vec::new()),
            inner_loops: Vec::new(),
            fit_at_bed: Vec::new(),
            min_wall_mm: None,
        }
    }

    fn orientation(part: &str, copies: u32) -> Orientation {
        Orientation {
            part: part.into(),
            source: "face".into(),
            up: [0.0, 0.0, 1.0],
            turned: "as modelled".into(),
            score: 0.0,
            terms: Default::default(),
            measures: Value::Null,
            as_modelled: Value::Null,
            preferred_by: None,
            overridden: None,
            candidates: Vec::new(),
            explanation: String::new(),
            copies,
            nozzle_id: 1,
            facts: None,
        }
    }

    /// Facts that hold fewer pieces than the orientations' copies add up to are not judged,
    /// whether a plate is chosen or not; nothing is sliced past their end.
    #[test]
    fn facts_with_fewer_pieces_than_the_copies_are_not_judged() {
        let facts = serde_json::to_value(
            PlateFacts::new(hotend_settings::model::Family::Pla, vec![piece()]).unwrap(),
        )
        .unwrap();
        for plate in [None, Some("textured-pei".to_owned())] {
            let settings = Settings {
                plate_type: plate.clone(),
                ..Settings::default()
            };
            let basis = PlanBasis::new(&settings, facts.clone(), 3);
            let verdict = judge(&basis, &[orientation("a", 1), orientation("b", 2)]).unwrap();
            assert_eq!(
                verdict.printability,
                Printability::not_judged(),
                "{plate:?}"
            );
        }
        // The same facts with the right count are judged.
        let basis = PlanBasis::new(&Settings::default(), facts, 1);
        let verdict = judge(&basis, &[orientation("a", 1)]).unwrap();
        assert_ne!(verdict.printability.status, VerdictStatus::NotJudged);
    }

    /// The verdict of one piece per part, of the given heights, in `family` on `plate`, with
    /// the rows people read and the assistant's lines.
    fn judged_parts(
        material: (&str, &str),
        family: hotend_settings::model::Family,
        plate: &str,
        parts: &[(&str, f64)],
    ) -> (Printability, Vec<super::super::VerdictRow>, Vec<String>) {
        let pieces = parts
            .iter()
            .map(|(_, height)| PieceFacts {
                height_mm: *height,
                ..piece()
            })
            .collect();
        let facts = serde_json::to_value(PlateFacts::new(family, pieces).unwrap()).unwrap();
        let mut settings = Settings {
            plate_type: Some(plate.to_owned()),
            ..Settings::default()
        };
        settings.material.id = material.0.into();
        settings.material.family = material.1.into();
        let basis = PlanBasis::new(&settings, facts, parts.len());
        let orientations: Vec<Orientation> =
            parts.iter().map(|(name, _)| orientation(name, 1)).collect();
        let verdict = judge(&basis, &orientations).unwrap().printability;
        let rows = super::super::verdict_text::rows(&verdict).unwrap();
        let lines = super::super::verdict_text::lines(&verdict).unwrap();
        (verdict, rows, lines)
    }

    fn texts(rows: &[super::super::VerdictRow]) -> Vec<String> {
        rows.iter().map(|row| row.text.clone()).collect()
    }

    /// Two parts that both carry the plate's block (a material that must not go on that
    /// plate): no part is named, and the block's sentence is said once, in one problem row.
    #[test]
    fn a_block_every_part_carries_names_no_part_and_is_said_once() {
        let (verdict, rows, lines) = judged_parts(
            ("tpu-generic", "TPU"),
            hotend_settings::model::Family::Tpu,
            "cool",
            &[("lid", 10.0), ("base", 12.0)],
        );
        let blocked = verdict.blocked.clone().unwrap();
        assert_eq!(blocked.code, "plate_material_conflict", "{verdict:?}");
        assert_eq!(blocked.part, None);
        assert!(verdict.parts.iter().all(|line| line.blocked.is_some()));
        // The plate that works is the Modeler's to find (`works_on`); here only its row.
        let problems: Vec<_> = rows
            .iter()
            .filter(|row| row.kind == super::super::RowKind::Problem && row.key != "works")
            .collect();
        assert_eq!(problems.len(), 1, "{rows:?}");
        assert_eq!(problems[0].key, "plate");
        let said = |all: &[String]| {
            all.iter()
                .filter(|text| text.contains(&blocked.sentence))
                .count()
        };
        assert_eq!(said(&texts(&rows)), 1, "{rows:?}");
        assert_eq!(said(&lines), 1, "{lines:?}");
        for text in texts(&rows).iter().chain(&lines) {
            assert!(
                !text.contains("lid") && !text.contains("base"),
                "a part is named: {text}"
            );
        }
    }

    /// One tall part beside a low one: the plate's block is the tall part's, which is named
    /// once, on the plate's row; its own row (the same sentence) is not repeated.
    #[test]
    fn a_tall_part_beside_a_low_one_is_named_once() {
        let (verdict, rows, lines) = judged_parts(
            ("pla-generic", "PLA"),
            hotend_settings::model::Family::Pla,
            "textured-pei",
            &[("stub", 10.0), ("tower", 160.0)],
        );
        let blocked = verdict.blocked.clone().unwrap();
        assert_eq!(blocked.code, "tall_part_unmeasured", "{verdict:?}");
        assert_eq!(blocked.part.as_deref(), Some("tower"));
        let named = |all: &[String]| all.iter().filter(|text| text.contains("tower")).count();
        assert_eq!(named(&texts(&rows)), 1, "{rows:?}");
        assert_eq!(named(&lines), 1, "{lines:?}");
        assert!(
            rows[0]
                .text
                .starts_with("Not planned on the Textured PEI plate because of tower. The tallest"),
            "{rows:?}"
        );
        assert!(
            !texts(&rows).iter().any(|text| text.contains("stub")),
            "{rows:?}"
        );
    }

    /// Two tall parts of different heights: no part is named (both carry the block); the plate
    /// row says the tallest, and the second part's own row says its own height.
    #[test]
    fn two_tall_parts_give_the_plate_row_and_the_second_parts_own_row() {
        let (verdict, rows, lines) = judged_parts(
            ("pla-generic", "PLA"),
            hotend_settings::model::Family::Pla,
            "textured-pei",
            &[("tower", 160.0), ("spire", 150.0)],
        );
        let blocked = verdict.blocked.clone().unwrap();
        assert_eq!(blocked.code, "tall_part_unmeasured", "{verdict:?}");
        assert_eq!(blocked.part, None);
        let problems: Vec<_> = rows
            .iter()
            .filter(|row| row.kind == super::super::RowKind::Problem && row.key != "works")
            .map(|row| (row.key.as_str(), row.text.as_str()))
            .collect();
        assert_eq!(problems.len(), 2, "{rows:?}");
        assert_eq!(problems[0].0, "plate");
        assert!(problems[0].1.contains("160 mm tall"), "{rows:?}");
        assert_eq!(problems[1].0, "part:spire");
        assert!(
            problems[1].1.starts_with("spire alone is not planned. ")
                && problems[1].1.contains("150 mm tall"),
            "{rows:?}"
        );
        assert!(
            !texts(&rows).iter().any(|text| text.contains("tower")),
            "{rows:?}"
        );
        assert_eq!(
            lines.iter().filter(|line| line.contains("alone")).count(),
            1,
            "{lines:?}"
        );
    }

    /// The writer's cap is the reader's: a sentence cut by the writer, marker included, is
    /// within it, and one byte more is not read back.
    #[test]
    fn a_cut_block_sentence_is_within_the_cap_the_reader_holds_it_to() {
        for one in ["é", "€", "a"] {
            let cut = bounded_sentence(&one.repeat(3000));
            assert!(cut.len() <= MAX_BLOCK_SENTENCE, "{one}: {}", cut.len());
            assert!(cut.ends_with("… [truncated]"));
            let mut verdict = Printability::not_judged();
            verdict.blocked = Some(Blocked {
                code: "tall_part_unmeasured".into(),
                part: None,
                sentence: cut,
            });
            assert!(verdict.within_bounds());
        }
        let mut verdict = Printability::not_judged();
        verdict.blocked = Some(Blocked {
            code: "tall_part_unmeasured".into(),
            part: None,
            sentence: "a".repeat(MAX_BLOCK_SENTENCE + 1),
        });
        assert!(!verdict.within_bounds());
    }
}
