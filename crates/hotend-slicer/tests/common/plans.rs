//! Print plans computed by `hotend-settings` through its public API, for the tests that
//! slice or judge with Hotend's print settings.

use hotend_settings::facts::{PieceFacts, PlateFacts};
use hotend_settings::inputs::{
    Capabilities, History, PlanInputs, PrinterFacts, Setup, SlotFeed, Spool,
};
use hotend_settings::model::{Colour, Family, MaterialId, PlateType, ProcessPreset, SpoolSlot};
use hotend_settings::{Changes, PrintPlan, PrintSettings, RuleBook};

/// A plan for one piece of PLA on the Textured PEI plate: one grey spool of `pla-generic` in
/// AMS slot 1, the X2D as the core derives it, the standard preset installed.
pub fn plan_for(piece: PieceFacts) -> PrintPlan {
    plan_with(piece, Changes::none(), Capabilities::none())
}

/// As [`plan_for`], with `changes` asked for and `capabilities` verified beside the standard
/// preset.
pub fn plan_with(piece: PieceFacts, changes: Changes, capabilities: Capabilities) -> PrintPlan {
    plan_on(piece, changes, capabilities, PlateType::TexturedPei)
}

/// As [`plan_with`], on `plate`.
pub fn plan_on(
    piece: PieceFacts,
    changes: Changes,
    capabilities: Capabilities,
    plate: PlateType,
) -> PrintPlan {
    RuleBook::builtin()
        .unwrap()
        .plan(&inputs_on(piece, changes, capabilities, plate))
        .unwrap()
}

/// The inputs of [`plan_on`].
pub fn inputs_on(
    piece: PieceFacts,
    changes: Changes,
    capabilities: Capabilities,
    plate: PlateType,
) -> PlanInputs {
    let material = MaterialId::parse("pla-generic").unwrap();
    let feeds = vec![SlotFeed {
        slot: SpoolSlot::Ams(1),
        nozzle_id: 1,
        main: true,
    }];
    PlanInputs {
        facts: PlateFacts::new(Family::Pla, vec![piece]).unwrap(),
        material: material.clone(),
        setup: Setup::new(
            Some(plate),
            vec![Spool {
                slot: SpoolSlot::Ams(1),
                material_id: material,
                family: Family::Pla,
                colour: Colour::parse("#898989").unwrap(),
                silk: false,
            }],
        )
        .unwrap(),
        spool_choice: None,
        reading: None,
        printer: PrinterFacts::new(0.4, 0.28, 70, feeds).unwrap(),
        history: History::default(),
        calibration: None,
        gauge: false,
        intent: None,
        level: None,
        changes,
        capabilities: capabilities.with_preset(ProcessPreset::Standard020),
        baseline: None,
    }
}

/// A piece by contact area, contact perimeter, contact span and height, with no overhang.
pub fn piece_facts(contact: f64, perimeter: f64, span: f64, height: f64) -> PieceFacts {
    PieceFacts {
        contact_mm2: contact,
        contact_perimeter_mm: perimeter,
        strip_width_mm: 2.0 * contact / perimeter,
        contact_span_mm: span,
        height_mm: height,
        slenderness: height / contact.sqrt(),
        overhang_mm2: 0.0,
        fit_overhang_mm2: 0.0,
        overhang_over_part_mm2: 0.0,
        overhang_regions: Some(Vec::new()),
        inner_loops: Vec::new(),
        fit_at_bed: Vec::new(),
        min_wall_mm: None,
    }
}

/// The proven holder recipe as a plan gives it: a thin strip on the bed (2 mm wide) fires the
/// thin-wall brim rule, so level 1: outer brim 5 mm with no gap, first layer 20 and 30 mm/s,
/// bed 65 and 60 C, part fan off for 3 layers, auxiliary fans 0 on the first layer and at most
/// 30 percent, three walls, one grey Generic PLA.
pub fn recipe_settings() -> PrintSettings {
    plan_for(piece_facts(400.0, 400.0, 60.0, 10.0))
        .settings
        .expect("the recipe plan is not blocked")
}

/// The recipe's piece with 30 mm2 of overhang that is not classified (it counts whole and
/// forces nothing) and none of it above the piece: the plan switches supports on, standing on
/// the bed only.
pub fn supported_settings() -> PrintSettings {
    let mut piece = piece_facts(400.0, 400.0, 60.0, 10.0);
    piece.overhang_mm2 = 30.0;
    piece.overhang_regions = None;
    plan_for(piece)
        .settings
        .expect("the supported plan is not blocked")
}

/// [`supported_settings`] with one support value asked for by the person: a support kind
/// (normal supports, which the plan offers only where they are verified) or an angle.
pub fn supported_settings_asking(
    field: hotend_settings::model::Field,
    value: hotend_settings::model::Value,
) -> PrintSettings {
    use hotend_settings::inputs::Asker;
    let mut piece = piece_facts(400.0, 400.0, 60.0, 10.0);
    piece.overhang_mm2 = 30.0;
    piece.overhang_regions = None;
    let changes = Changes::none().with(field, value, Asker::Person).unwrap();
    let capabilities = Capabilities::none()
        .with_value(hotend_settings::model::Field::SupportsKind, "normal")
        .unwrap();
    plan_with(piece, changes, capabilities)
        .settings
        .expect("the supported plan is not blocked")
}

/// The recipe's piece in PETG (`petg-basic` in AMS slot 1) on the Textured PEI plate.
pub fn petg_settings() -> PrintSettings {
    petg_settings_on(PlateType::TexturedPei)
}

/// The recipe's piece in PETG (`petg-basic` in AMS slot 1) on `plate`.
pub fn petg_settings_on(plate: PlateType) -> PrintSettings {
    let material = MaterialId::parse("petg-basic").unwrap();
    let feeds = vec![SlotFeed {
        slot: SpoolSlot::Ams(1),
        nozzle_id: 1,
        main: true,
    }];
    let inputs = PlanInputs {
        facts: PlateFacts::new(Family::Petg, vec![piece_facts(400.0, 400.0, 60.0, 10.0)]).unwrap(),
        material: material.clone(),
        setup: Setup::new(
            Some(plate),
            vec![Spool {
                slot: SpoolSlot::Ams(1),
                material_id: material,
                family: Family::Petg,
                colour: Colour::parse("#898989").unwrap(),
                silk: false,
            }],
        )
        .unwrap(),
        spool_choice: None,
        reading: None,
        printer: PrinterFacts::new(0.4, 0.28, 70, feeds).unwrap(),
        history: History::default(),
        calibration: None,
        gauge: false,
        intent: None,
        level: None,
        changes: Changes::none(),
        capabilities: Capabilities::none().with_preset(ProcessPreset::Standard020),
        baseline: None,
    };
    RuleBook::builtin()
        .unwrap()
        .plan(&inputs)
        .unwrap()
        .settings
        .expect("the PETG plan is not blocked")
}

/// A plan with no brim rule: level 0, the card's values for a calm piece.
pub fn stock_settings() -> PrintSettings {
    plan_for(piece_facts(2400.0, 200.0, 60.0, 20.0))
        .settings
        .expect("the calm plan is not blocked")
}

/// A calm piece with walls of 1.6 mm: level 0 (first layer 30 and 50 mm/s) with three wall
/// loops (MAT-1), as the bundled example is planned.
pub fn calm_thin_walled_settings() -> PrintSettings {
    let mut piece = piece_facts(2400.0, 200.0, 60.0, 20.0);
    piece.min_wall_mm = Some(1.6);
    plan_for(piece)
        .settings
        .expect("the calm plan is not blocked")
}

/// A very slender piece (12 by 12 mm, 80 mm tall): level 2 with gentle motion, whose motion
/// limits have never been sliced with.
pub fn slender_settings() -> PrintSettings {
    slender_settings_on(PlateType::TexturedPei)
}

/// The slender plan on Textured PEI with `changes` asked for and a gauge's first layer height
/// `calibrated_first_layer_mm` recorded (its other values those of the stock profile).
pub fn slender_settings_with(
    changes: Changes,
    calibrated_first_layer_mm: Option<f64>,
) -> PrintSettings {
    use hotend_settings::signature::{FitSignature, SignatureParts};
    let mut inputs = inputs_on(
        piece_facts(144.0, 48.0, 12.0, 80.0),
        changes,
        Capabilities::none(),
        PlateType::TexturedPei,
    );
    inputs.calibration = calibrated_first_layer_mm.map(|first_layer_height_mm| {
        FitSignature::new(SignatureParts {
            process: ProcessPreset::Standard020,
            layer_height_mm: 0.2,
            first_layer_height_mm,
            first_layer_line_width_mm: 0.5,
            elephant_foot_mm: 0.15,
            outer_wall_cap_mm_s: None,
            first_layer_bed_c: 65,
            layers_bed_c: 60,
            brim_gap_mm: 0.0,
            material_id: MaterialId::parse("pla-generic").unwrap(),
            nozzle_id: 1,
        })
        .unwrap()
    });
    RuleBook::builtin()
        .unwrap()
        .plan(&inputs)
        .unwrap()
        .settings
        .expect("the slender plan is not blocked")
}

/// The slender plan on `plate`.
pub fn slender_settings_on(plate: PlateType) -> PrintSettings {
    plan_on(
        piece_facts(144.0, 48.0, 12.0, 80.0),
        Changes::none(),
        Capabilities::none(),
        plate,
    )
    .settings
    .expect("the slender plan is not blocked")
}

/// A thin-walled shell of Generic TPU (walls of 1.5 mm, as a phone case has) from the outside
/// holder of the main nozzle on the Textured PEI plate, as the rules plan it: the outer wall
/// at most 30 mm/s, leaning walls included.
pub fn tpu_settings() -> PrintSettings {
    tpu_settings_under(RuleBook::builtin().unwrap())
}

/// [`tpu_settings`] without the card's limit for the outer wall: the installed profile's own
/// speeds, for the comparison a measurement needs. No build of Hotend plans like this.
pub fn tpu_settings_without_the_outer_wall_cap() -> PrintSettings {
    let cap = "outer_wall_cap_mm_s = 30\nouter_wall_cap_mark = \"judgment\"\n";
    tpu_settings_with_data(&[], &[(cap, "")])
}

/// [`tpu_settings`] with the card's limit for the outer wall at `cap` mm/s in place of 30.
pub fn tpu_settings_with_the_outer_wall_cap(cap: u32) -> PrintSettings {
    let line = "outer_wall_cap_mm_s = 30\n";
    let new = format!("outer_wall_cap_mm_s = {cap}\n");
    tpu_settings_with_data(&[], &[(line, new.as_str())])
}

/// [`tpu_settings`] with the outer wall limit, but with its decision on overhangs taken out:
/// the slicer's own overhang speeds, for the comparison a measurement needs. No plan is like
/// this; the test makes it from the plan's settings.
pub fn tpu_settings_without_the_overhang_limit() -> PrintSettings {
    tpu_settings()
        .without(hotend_settings::model::Field::OverhangWallSpeedCap)
        .unwrap()
}

/// [`tpu_settings`] under the rule data with each `(old, new)` of `rules` and `cards` replaced
/// (each old text exactly once).
fn tpu_settings_with_data(rules: &[(&str, &str)], cards: &[(&str, &str)]) -> PrintSettings {
    let change = |text: &str, edits: &[(&str, &str)]| {
        let mut text = text.to_owned();
        for (old, new) in edits {
            assert_eq!(text.matches(old).count(), 1, "{old}");
            text = text.replace(old, new);
        }
        text
    };
    tpu_settings_under(
        &RuleBook::from_toml(
            &change(
                include_str!("../../../hotend-settings/data/print-rules.toml"),
                rules,
            ),
            &change(
                include_str!("../../../hotend-settings/data/print-cards.toml"),
                cards,
            ),
            include_str!("../../../hotend-settings/data/intents.toml"),
            include_str!("../../../hotend-settings/data/sentences.toml"),
        )
        .unwrap(),
    )
}

fn tpu_settings_under(book: &RuleBook) -> PrintSettings {
    let mut piece = piece_facts(400.0, 400.0, 60.0, 10.0);
    piece.min_wall_mm = Some(1.5);
    let material = MaterialId::parse("tpu-generic").unwrap();
    let slot = SpoolSlot::ExternalMain;
    let mut inputs = inputs_on(
        piece,
        Changes::none(),
        Capabilities::none(),
        PlateType::TexturedPei,
    );
    inputs.facts = PlateFacts::new(Family::Tpu, inputs.facts.pieces().to_vec()).unwrap();
    inputs.material = material.clone();
    inputs.setup = Setup::new(
        Some(PlateType::TexturedPei),
        vec![Spool {
            slot,
            material_id: material,
            family: Family::Tpu,
            colour: Colour::parse("#898989").unwrap(),
            silk: false,
        }],
    )
    .unwrap();
    inputs.printer = PrinterFacts::new(
        0.4,
        0.28,
        70,
        vec![SlotFeed {
            slot,
            nozzle_id: 1,
            main: true,
        }],
    )
    .unwrap();
    book.plan(&inputs)
        .unwrap()
        .settings
        .expect("the TPU plan is not blocked")
}

/// The settings block a slicer would echo for `settings`, as `(key, value)` lines: the asked
/// value for every field that applies, a made-up value inside the field range for the others,
/// the sticking baseline for an unwritten sticking field. Six-entry keys are echoed per
/// extruder. Keys are Hotend keymap keys; every value is made up here.
pub fn echo_lines(settings: &PrintSettings) -> Vec<(String, String)> {
    use hotend_settings::model::Field;
    use hotend_slicer::keymap::{Form, Keymap, Shape};
    let keymap = Keymap::builtin().unwrap();
    let bed = hotend_slicer::SystemProfiles::builtin()
        .unwrap()
        .bed_type(settings.plate_type().unwrap().as_str())
        .unwrap()
        .clone();
    let mut lines = Vec::new();
    for row in keymap.rows().iter().filter(|row| row.enabled) {
        let value = settings.get(row.field);
        let asked = (Keymap::applies(row, settings) && !value.is_unset())
            .then(|| row.format(&value, &bed.slicer_value))
            .flatten();
        let text = asked.unwrap_or_else(|| match (row.field, row.form) {
            (Field::ElephantFoot, _) => "0.15".to_owned(),
            (Field::FirstLayerHeight, _) => "0.2".to_owned(),
            (Field::FirstLayerLineWidth, _) => "0.5".to_owned(),
            (_, Form::Integer | Form::Decimal2) => {
                let (min, max) = row.range.unwrap();
                hotend_slicer::keymap::decimal_text(((min + max) / 2.0).round())
            }
            (_, Form::Percent) => "15%".to_owned(),
            (_, Form::Flag01) => "0".to_owned(),
            (_, Form::Enum) => row.tokens[0].1.clone(),
            (_, Form::Colour) => "#898989".to_owned(),
            (_, Form::Plate) => bed.slicer_value.clone(),
        });
        let echoed = match row.shape {
            Shape::PerVariant => format!("{text},{text}"),
            _ => text,
        };
        lines.push((row.key.clone(), echoed));
    }
    lines
}

/// [`echo_lines`] as the comment lines of a settings block.
pub fn echo_block(settings: &PrintSettings) -> String {
    echo_lines(settings)
        .iter()
        .map(|(key, value)| format!("; {key} = {value}\n"))
        .collect()
}
