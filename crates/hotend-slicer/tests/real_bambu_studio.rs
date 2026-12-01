//! Tests against a real Bambu Studio, when one is installed where the sandbox can run it
//! (Linux, macOS). They settle what the recorded output and the stand-in cannot: that the
//! program starts inside the sandbox, that the profiles of its installation are found and
//! flattened, that it accepts Hotend's command line (the plate type and the filament map
//! above all) and that Hotend reads what it writes.
//!
//! Bambu Studio is optional and Hotend never installs it, so these tests are not part of
//! `cargo test`: they are marked `ignore`. Where a Bambu Studio is installed, run them with
//!
//! ```text
//! cargo test -p hotend-slicer --test real_bambu_studio -- --ignored --nocapture --test-threads 1
//! ```
//!
//! Name the program with `HOTEND_BAMBU_STUDIO` when it is not on the `PATH`, and its
//! profile folder with `HOTEND_BAMBU_PROFILES` when it is not `resources/profiles` next to
//! or one folder above the program. Run like that, a test that finds no Bambu Studio fails:
//! a pass always means the real program ran. Each test prints what it saw; keep the output.
//!
//! They passed with Bambu Studio 02.09.01.70 on Linux. A failure is a finding about the real
//! program, to be read with the README. A slice that fails with `profile_unusable` names the
//! installed profile and the reason (not a preset of its role, or a G-code or script setting
//! where only the machine profile may have one): that is a finding about the installed
//! profiles.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::io::{Read, Write};

use common::*;
use hotend_slicer::{
    Installation, SYSTEM_PROFILES_ENV, SliceJob, Slicer, SlicerConfig, SlicerKind,
};

/// A slicer configured from the environment, as the application's backend does it.
fn slicer() -> Slicer {
    let mut config = SlicerConfig::new().unwrap();
    config.system_profiles = std::env::var_os(SYSTEM_PROFILES_ENV)
        .filter(|value| !value.is_empty())
        .map(Into::into);
    Slicer::new(config).unwrap()
}

/// The real Bambu Studio on this machine. Without one the test fails; only with
/// `HOTEND_TEST_ALLOW_SKIP=1` it is skipped instead (`None` after printing why).
fn real_bambu_studio(test: &str, slicer: &Slicer) -> Option<Installation> {
    if !sandbox_ready(test) {
        return None;
    }
    let found = slicer
        .detect_kind(SlicerKind::BambuStudio)
        .unwrap()
        .into_iter()
        .find(|i| !i.fake);
    if found.is_some() {
        return found;
    }
    let problem = "no Bambu Studio was found (set HOTEND_BAMBU_STUDIO to the program)";
    if std::env::var_os("HOTEND_TEST_ALLOW_SKIP").is_some_and(|v| v == "1") {
        println!("SKIPPED {test}: {problem}");
        return None;
    }
    panic!("{test} cannot run: {problem} (set HOTEND_TEST_ALLOW_SKIP=1 to skip instead)");
}

/// The box of the fixtures (20 x 30 x 10 mm) moved to X 100 to 120 and Y 100 to 130, well
/// inside the bed: the same 3MF with every vertex shifted. The measured run kept a plain
/// 3MF where its vertices lie.
fn shifted_box_job(dir: &JobDir) -> SliceJob {
    const SHIFT: f64 = 100.0;
    let source = std::fs::File::open(fixture("box_20x30x10.3mf")).unwrap();
    let mut archive = zip::ZipArchive::new(source).unwrap();
    let target = std::fs::File::create(dir.path.join("input/placed.3mf")).unwrap();
    let mut writer = zip::ZipWriter::new(target);
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        if name.ends_with(".model") {
            let text = String::from_utf8(bytes).unwrap();
            let mut moved = String::new();
            for (number, piece) in text.split("<vertex x=\"").enumerate() {
                if number == 0 {
                    moved.push_str(piece);
                    continue;
                }
                let (x, rest) = piece.split_once("\" y=\"").unwrap();
                let (y, rest) = rest.split_once('"').unwrap();
                let x: f64 = x.parse().unwrap();
                let y: f64 = y.parse().unwrap();
                moved.push_str(&format!(
                    "<vertex x=\"{}\" y=\"{}\"{rest}",
                    x + SHIFT,
                    y + SHIFT
                ));
            }
            bytes = moved.into_bytes();
        }
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&bytes).unwrap();
    }
    writer.finish().unwrap();

    let mut job = x2d_job(dir, "placed.3mf", vec![filament(1, "pla-basic", "PLA", 1)]);
    job.arrange = false;
    job.extents[0].min = [SHIFT, SHIFT, 0.0];
    job.extents[0].max = [SHIFT + 20.0, SHIFT + 30.0, 10.0];
    job.extents[0].placed = true;
    job
}

/// Prints everything a run left behind that a person needs to judge it.
fn show(dir: &JobDir) {
    for name in ["profiles/flatten-report.json", "output/result.json"] {
        match std::fs::read_to_string(dir.path.join(name)) {
            Ok(text) => println!("{name}: {text}"),
            Err(error) => println!("{name}: not there ({error})"),
        }
    }
    if let Ok(entries) = std::fs::read_dir(dir.path.join("output")) {
        let names: Vec<_> = entries.flatten().map(|e| e.file_name()).collect();
        println!("output folder: {names:?}");
    }
}

#[test]
#[ignore = "needs an installed Bambu Studio; run with `-- --ignored`"]
fn the_installed_bambu_studio_is_found_with_its_profiles() {
    let test = "the_installed_bambu_studio_is_found_with_its_profiles";
    let slicer = slicer();
    let Some(installation) = real_bambu_studio(test, &slicer) else {
        return;
    };
    // What `--help` gave inside the sandbox: a version, or a note saying why there is none.
    println!("found {installation:#?}");
    assert!(
        !installation.verdict.is_refused(),
        "the program cannot be used: {:?}",
        installation.verdict
    );
    let explicit = std::env::var_os(SYSTEM_PROFILES_ENV).map(std::path::PathBuf::from);
    let folder = hotend_slicer::system::profile_folder(&installation, explicit.as_deref())
        .expect("no `resources/profiles` next to the program; set HOTEND_BAMBU_PROFILES");
    println!("profile folder: {}", folder.display());
    for role in ["machine", "process", "filament"] {
        assert!(folder.join("BBL").join(role).is_dir(), "{role}");
    }
}

#[test]
#[ignore = "needs an installed Bambu Studio; run with `-- --ignored`"]
fn the_real_bambu_studio_slices_a_placed_box_for_the_measured_plate() {
    let test = "the_real_bambu_studio_slices_a_placed_box_for_the_measured_plate";
    let slicer = slicer();
    let Some(installation) = real_bambu_studio(test, &slicer) else {
        return;
    };
    let dir = JobDir::new(&[]);
    let mut job = shifted_box_job(&dir);
    // The plate of the measured run. The command line's own default, so this run differs
    // from the measured one only by Hotend's options.
    job.bed_type = Some("cool".into());
    let outcome = slicer.slice_with(&installation, &job);
    show(&dir);
    let result = outcome.unwrap();
    println!("{}", serde_json::to_string_pretty(&result).unwrap());

    // The file states the version even when the program printed none.
    assert_ne!(result.slicer.version, "unknown");
    assert_eq!(result.layers, Some(50), "10 mm at 0.2 mm layers");
    assert!(result.time_s.is_some_and(|seconds| seconds > 60.0));
    // A weight above zero: the filament settings were complete, so the flattening worked.
    assert!(result.filament[0].grams.is_some_and(|grams| grams > 0.5));
    assert_eq!(result.filament[0].nozzle_id, 1);
    let bed = result.bed.as_ref().unwrap();
    assert_eq!(bed.plate_type, "Cool Plate");
    assert_eq!(bed.temperature_c, Some(35.0), "measured for PLA Basic");
    // The box was printed where the file has it (the slice is refused otherwise), and the
    // extent was read from the moves of the G-code. The measured settings allow a brim of
    // up to 5 mm around a part (`brim_type = auto_brim`); whether this box gets one is
    // printed here.
    let extent = result.extent.as_ref().unwrap();
    println!("printed extent: {extent:?}");
    assert_eq!(extent.source, "gcode");
    assert!(extent.x[0] >= 94.0 && extent.x[1] <= 126.0, "{extent:?}");
    assert!(extent.y[0] >= 94.0 && extent.y[1] <= 136.0, "{extent:?}");
    // What Hotend set on top of the installation's profiles is named, and nothing had to
    // be left out of them.
    let overrides = result
        .warnings
        .iter()
        .find(|w| w.code == "profile_overrides")
        .expect("the overrides are reported");
    assert!(
        overrides.message.contains("curr_bed_type = Cool Plate"),
        "{}",
        overrides.message
    );
    for warning in &result.warnings {
        println!("warning {}: {}", warning.code, warning.message);
    }
    // The manual filament map was accepted and is what the file reports.
    let codes = codes(&result.warnings);
    assert!(!codes.contains(&"filament_map_unconfirmed"), "{codes:?}");
    assert!(!codes.contains(&"summary_disagrees"), "{codes:?}");
}

#[test]
#[ignore = "needs an installed Bambu Studio; run with `-- --ignored`"]
fn the_real_bambu_studio_slices_for_the_plate_hotend_asks_for() {
    let test = "the_real_bambu_studio_slices_for_the_plate_hotend_asks_for";
    let slicer = slicer();
    let Some(installation) = real_bambu_studio(test, &slicer) else {
        return;
    };
    // Every plate type of the table that has not been sliced with yet. A plate the program
    // does not accept under that name fails here with `bed_type_not_applied` (it sliced for
    // another plate) or `slicer_failed` (it refused the value).
    for (id, name) in [
        ("textured-pei", "Textured PEI Plate"),
        ("high-temp", "High Temp Plate"),
        ("engineering", "Engineering Plate"),
    ] {
        let dir = JobDir::new(&[]);
        let mut job = shifted_box_job(&dir);
        job.bed_type = Some(id.into());
        let outcome = slicer.slice_with(&installation, &job);
        if outcome.is_err() {
            show(&dir);
        }
        let result = outcome.unwrap_or_else(|error| panic!("{id}: {} ({error})", error.code()));
        let bed = result.bed.unwrap();
        println!(
            "{id}: sliced for `{}` at {:?} C",
            bed.plate_type, bed.temperature_c
        );
        assert_eq!(bed.plate_type, name);
        assert!(bed.temperature_c.is_some(), "{id}");
    }
}

#[test]
#[ignore = "needs an installed Bambu Studio; run with `-- --ignored`"]
fn the_real_bambu_studio_reports_a_model_it_cannot_slice() {
    let test = "the_real_bambu_studio_reports_a_model_it_cannot_slice";
    let slicer = slicer();
    let Some(installation) = real_bambu_studio(test, &slicer) else {
        return;
    };
    let dir = JobDir::new(&[]);
    // A 3MF archive with the parts of a model and nothing else, so that Hotend hands it
    // on, whose model is not a model.
    let broken = zip_of(&[
        (
            "[Content_Types].xml",
            b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><Types/>".as_slice(),
        ),
        ("3D/3dmodel.model", b"this is not a model".as_slice()),
    ]);
    std::fs::write(dir.path.join("input/broken.3mf"), broken).unwrap();
    let mut job = x2d_job(&dir, "broken.3mf", vec![filament(1, "pla-basic", "PLA", 1)]);
    job.bed_type = Some("cool".into());
    let error = slicer.slice_with(&installation, &job).unwrap_err();
    show(&dir);
    // Which of the two it is says how the real program fails: with a result file that
    // carries its return code and words (`slicer_failed`), or without one
    // (`result_missing`). Either way nothing is taken for a sliced file.
    println!("a broken model gives `{}`: {error}", error.code());
    assert!(
        ["slicer_failed", "result_missing"].contains(&error.code()),
        "{}",
        error.code()
    );
}

/// Copies a file a run made into the folder `HOTEND_KEEP_REAL_OUTPUT` names, when it is set,
/// so that a person can inspect it. Outputs stay outside the repository.
fn keep(file: &std::path::Path, name: &str) {
    if let Some(folder) = std::env::var_os("HOTEND_KEEP_REAL_OUTPUT").filter(|v| !v.is_empty()) {
        let target = std::path::Path::new(&folder).join(name);
        std::fs::copy(file, &target).unwrap();
        println!("kept {}", target.display());
    }
}

/// The placed box with the holder recipe: Generic PLA, the Textured PEI plate, the fitted
/// 0.4 mm nozzle and the print settings of a plan that gives level 1 with a 5 mm brim.
fn recipe_job(dir: &JobDir) -> SliceJob {
    let mut job = shifted_box_job(dir);
    job.filaments = vec![filament(1, "pla-generic", "PLA", 1)];
    job.bed_type = Some("textured-pei".into());
    job.print_settings = Some(recipe_settings());
    job.nozzle_diameter_mm = Some(0.4);
    job
}

#[test]
#[ignore = "needs an installed Bambu Studio; run with `-- --ignored`"]
fn the_real_bambu_studio_slices_with_the_holder_recipe_and_the_proof_passes() {
    let test = "the_real_bambu_studio_slices_with_the_holder_recipe_and_the_proof_passes";
    let slicer = slicer();
    let Some(installation) = real_bambu_studio(test, &slicer) else {
        return;
    };
    let dir = JobDir::new(&[]);
    let job = recipe_job(&dir);
    let outcome = slicer.slice_with(&installation, &job);
    show(&dir);
    let result = outcome.unwrap_or_else(|error| panic!("{}: {error}", error.code()));
    println!(
        "recipe slice: {:?} layers, {:?} g, {:?} s",
        result.layers, result.filament[0].grams, result.time_s
    );
    keep(&dir.path.join(&result.output), "recipe-slice.gcode.3mf");
    for warning in &result.warnings {
        println!("warning {}: {}", warning.code, warning.message);
    }
    let codes = codes(&result.warnings);
    // The proof ran inside the slice and passed; otherwise the slice is an error.
    assert!(codes.contains(&"print_settings_proven"), "{codes:?}");
    assert!(!codes.contains(&"print_settings_missing"), "{codes:?}");
    let bed = result.bed.as_ref().unwrap();
    assert_eq!(bed.plate_type, "Textured PEI Plate");
    assert_eq!(bed.temperature_c, Some(65.0));
    // What Hotend put on top is listed: the plate, the brim, the speeds, the bed and fans.
    let overrides = result
        .warnings
        .iter()
        .find(|w| w.code == "profile_overrides")
        .unwrap();
    for part in [
        "curr_bed_type = Textured PEI Plate",
        "brim_type = outer_only",
        "initial_layer_speed = 20",
        "textured_plate_temp_initial_layer = 65",
        "wall_loops = 3",
        "enable_prime_tower = 0",
    ] {
        assert!(
            overrides.message.contains(part),
            "{part}: {}",
            overrides.message
        );
    }

    // A very slender piece gets level 2: on Textured PEI a first layer of 0.25 mm and gentle
    // motion, all four sliced and measured on 30 November 2026. The plan slices, the proof
    // passes, the four values are written with the entries measured, and the file's commands
    // show them.
    let slender_settings = slender_settings();
    let mut slender = recipe_job(&dir);
    slender.print_settings = Some(slender_settings.clone());
    let result = slicer
        .slice_with(&installation, &slender)
        .unwrap_or_else(|error| panic!("slender plan: {}: {error}", error.code()));
    let slender_codes = common::codes(&result.warnings);
    assert!(
        slender_codes.contains(&"print_settings_proven"),
        "{slender_codes:?}"
    );
    let overrides = result
        .warnings
        .iter()
        .find(|w| w.code == "profile_overrides")
        .unwrap();
    let written: Vec<&str> = overrides
        .message
        .split_once(": ")
        .map_or(Vec::new(), |(_, list)| list.split(", ").collect());
    for (key, value) in [
        ("initial_layer_print_height", "0.25"),
        ("outer_wall_speed", "100,100,100,50,50,50"),
        ("default_acceleration", "4000,4000,4000,1000,1000,1000"),
        ("outer_wall_acceleration", "2000,2000,2000,1000,1000,1000"),
    ] {
        let found: Vec<&&str> = written
            .iter()
            .filter(|item| item.starts_with(&format!("{key} = ")))
            .collect();
        assert_eq!(
            found,
            [&format!("{key} = {value}").as_str()],
            "{}",
            overrides.message
        );
    }
    let output = dir.path.join(&result.output);
    let expected = hotend_slicer::proof::Expected::for_settings(&slender_settings, None).unwrap();
    let report = hotend_slicer::proof::check_sliced_file(&output, 1, &expected).unwrap();
    assert!(report.passed(), "{}", report.sentence());
    let fact = |id: &str| {
        let fact = report.facts.iter().find(|fact| fact.id == id).unwrap();
        assert!(fact.ok, "{id}: {fact:?}");
        (fact.asked, fact.measured)
    };
    assert_eq!(fact("first_layer_height"), (Some(0.25), Some(0.25)));
    assert_eq!(fact("second_layer_height"), (Some(0.45), Some(0.45)));
    for (id, limit) in [
        ("outer_wall_speed", 100.0),
        ("acceleration", 4000.0),
        ("outer_wall_acceleration", 2000.0),
    ] {
        let (asked, measured) = fact(id);
        assert_eq!(asked, Some(limit), "{id}");
        assert!(
            measured.is_some_and(|value| value > 0.0 && value <= limit),
            "{id}: {measured:?}"
        );
    }

    // The same plan with one value never sliced is refused before the program runs, naming
    // that setting: a first layer of 0.24 mm (from a gauge's record), and an outer wall limit
    // of 90 mm/s.
    use hotend_settings::Changes;
    use hotend_settings::inputs::Asker;
    use hotend_settings::model::{Field, Value};
    let lower_wall = Changes::none()
        .with(Field::OuterWallSpeedCap, Value::Whole(90), Asker::Person)
        .unwrap();
    for (settings, named) in [
        (
            slender_settings_with(Changes::none(), Some(0.24)),
            "first layer height of 0.24 mm",
        ),
        (
            slender_settings_with(lower_wall, None),
            "outer wall speed limit of 90 mm/s",
        ),
    ] {
        let mut unmeasured = recipe_job(&dir);
        unmeasured.print_settings = Some(settings);
        let error = slicer.slice_with(&installation, &unmeasured).unwrap_err();
        println!("never sliced: {}: {error}", error.code());
        assert_eq!(error.code(), "setting_unmeasured", "{error}");
        assert!(error.to_string().contains(named), "{named}: {error}");
    }
}

/// The G-code text of plate 1 inside a sliced 3MF.
fn plate_gcode(file: &std::path::Path) -> String {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(file).unwrap()).unwrap();
    let mut entry = archive.by_name("Metadata/plate_1.gcode").unwrap();
    let mut text = String::new();
    entry.read_to_string(&mut text).unwrap();
    text
}

/// What a sliced file itself says about its brim: the value of `brim_type` in its settings
/// block, and how many brim features its first layer and the whole file have.
fn brim_in_file(gcode: &str) -> (Option<String>, usize, usize) {
    let echoed = gcode.lines().find_map(|line| {
        line.strip_prefix("; brim_type = ")
            .map(|value| value.trim().to_owned())
    });
    let layers: Vec<&str> = gcode.split("; CHANGE_LAYER").collect();
    let first_layer = layers.get(1).copied().unwrap_or("");
    let brim = "; FEATURE: Brim";
    (
        echoed,
        first_layer.matches(brim).count(),
        gcode.matches(brim).count(),
    )
}

#[test]
#[ignore = "needs an installed Bambu Studio; run with `-- --ignored`"]
fn the_real_bambu_studio_slices_without_a_brim_when_the_plan_has_none() {
    // The measurement behind `verified_texts = [..., "no_brim"]` of `brim_type` in the keymap
    // (18 November 2026, Linux build 02.09.01.70): the calm plan (level 0, no brim) on the
    // placed box with Generic PLA on the Textured PEI plate. It passes only when
    // the file's settings say `no_brim`, its first layer (and every other) has no brim
    // feature, and the proof of the plan passes.
    let test = "the_real_bambu_studio_slices_without_a_brim_when_the_plan_has_none";
    let slicer = slicer();
    let Some(installation) = real_bambu_studio(test, &slicer) else {
        return;
    };
    let dir = JobDir::new(&[]);
    let mut job = recipe_job(&dir);
    let settings = stock_settings();
    assert_eq!(
        settings.get(hotend_settings::model::Field::BrimKind),
        hotend_settings::model::Value::Token("none")
    );
    job.print_settings = Some(settings.clone());
    let outcome = slicer.slice_with(&installation, &job);
    show(&dir);
    let result = outcome.unwrap_or_else(|error| panic!("{}: {error}", error.code()));
    let output = dir.path.join(&result.output);
    keep(&output, "no-brim-slice.gcode.3mf");
    println!(
        "no-brim slice: {:?} layers, {:?} g, {:?} s",
        result.layers, result.filament[0].grams, result.time_s
    );
    let codes = codes(&result.warnings);
    assert!(codes.contains(&"print_settings_proven"), "{codes:?}");
    let overrides = result
        .warnings
        .iter()
        .find(|w| w.code == "profile_overrides")
        .unwrap();
    println!("overrides: {}", overrides.message);
    assert!(
        overrides.message.contains("brim_type = no_brim"),
        "{}",
        overrides.message
    );
    // The slicer's own output, read here without Hotend's proof.
    let (echoed, first_layer, whole) = brim_in_file(&plate_gcode(&output));
    println!(
        "file: brim_type = {echoed:?}, brim features on layer 1: {first_layer}, in the file: {whole}"
    );
    assert_eq!(echoed.as_deref(), Some("no_brim"));
    assert_eq!(first_layer, 0);
    assert_eq!(whole, 0);
    // And Hotend's proof of the plan on the same file.
    let expected = hotend_slicer::proof::Expected::for_settings(&settings, None).unwrap();
    let report = hotend_slicer::proof::check_sliced_file(&output, 1, &expected).unwrap();
    assert!(report.passed(), "{}", report.sentence());
    let brim = report.facts.iter().find(|fact| fact.id == "brim").unwrap();
    assert_eq!(brim.measured, Some(0.0));

    // The same box with the holder recipe: the file says `outer_only` and its first layer
    // has the brim, so the reading above is not blind to a brim.
    let dir = JobDir::new(&[]);
    let job = recipe_job(&dir);
    let result = slicer.slice_with(&installation, &job).unwrap();
    let (echoed, first_layer, _) = brim_in_file(&plate_gcode(&dir.path.join(&result.output)));
    println!("recipe file: brim_type = {echoed:?}, brim features on layer 1: {first_layer}");
    assert_eq!(echoed.as_deref(), Some("outer_only"));
    assert!(first_layer > 0);
}

#[test]
#[ignore = "needs an installed Bambu Studio; run with `-- --ignored`"]
fn the_editable_project_of_a_small_plate_slices_alone_and_passes_the_proof() {
    let test = "the_editable_project_of_a_small_plate_slices_alone_and_passes_the_proof";
    let slicer = slicer();
    let Some(installation) = real_bambu_studio(test, &slicer) else {
        return;
    };
    let dir = JobDir::new(&[]);
    let job = recipe_job(&dir);
    let outcome = slicer.export_project_with(&installation, &job);
    show(&dir);
    for name in ["proof/output/result.json"] {
        if let Ok(text) = std::fs::read_to_string(dir.path.join(name)) {
            println!("{name}: {text}");
        }
    }
    let export = outcome.unwrap_or_else(|error| panic!("{}: {error}", error.code()));
    keep(&export.project, "recipe-project.3mf");
    keep(
        &dir.path.join("proof").join(&export.result.output),
        "recipe-project-resliced.gcode.3mf",
    );
    println!(
        "project: {} ({}), run C: {:?} layers, {:?} g, {:?} s",
        export.project.display(),
        export.sha256,
        export.result.layers,
        export.result.filament[0].grams,
        export.result.time_s
    );
    println!("changed keys: {:?}", export.keys.texts());
    assert!(export.proof.passed());
    // The lists the window writes for the holder slice, from the keys Hotend changed.
    let [process, filament, printer] = export.keys.texts();
    assert_eq!(
        process,
        "brim_object_gap;brim_type;curr_bed_type;enable_prime_tower;\
         initial_layer_infill_speed;initial_layer_speed;wall_loops"
    );
    assert_eq!(
        filament,
        "additional_cooling_fan_speed;close_fan_the_first_x_layers;first_x_layer_fan_speed;\
         first_x_layer_optional_fan_speed;optional_cooling_fan_speed;textured_plate_temp;\
         textured_plate_temp_initial_layer"
    );
    assert_eq!(printer, "");
    // The project on disk is the one that was hashed and proven.
    let bytes = std::fs::read(&export.project).unwrap();
    use sha2::Digest;
    let hex: String = sha2::Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(hex, export.sha256);
}

/// The feed rates (mm/s) of the moves that lay a line (X or Y with E) of `feature` on the
/// first layer of a G-code.
fn first_layer_feeds(gcode: &str, feature: &str) -> Vec<f64> {
    let first = gcode.split("; CHANGE_LAYER").nth(1).unwrap_or("");
    let (mut current, mut feed, mut feeds) = (None::<&str>, None::<f64>, Vec::new());
    for line in first.lines() {
        if let Some(name) = line.strip_prefix("; FEATURE: ") {
            current = Some(name.trim());
            continue;
        }
        if !(line.starts_with("G1 ") || line.starts_with("G2 ") || line.starts_with("G3 ")) {
            continue;
        }
        let words: Vec<&str> = line
            .split(';')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect();
        if let Some(f) = words.iter().find_map(|word| word.strip_prefix('F')) {
            feed = f.parse::<f64>().ok().map(|f| f / 60.0);
        }
        let extrudes = words.iter().any(|word| {
            word.strip_prefix('E')
                .and_then(|e| e.parse::<f64>().ok())
                .is_some_and(|e| e > 0.0)
        });
        // A move that only primes the nozzle (E without X or Y) lays no line.
        let moves = words
            .iter()
            .any(|word| word.starts_with('X') || word.starts_with('Y'));
        if extrudes && moves && current == Some(feature) {
            feeds.push(feed.unwrap_or(f64::NAN));
        }
    }
    feeds
}

/// The bundled example's plate (the cable box of `hotend demo`, laid out by Hotend's
/// engine), where it lies on the bed.
fn cable_box_job(dir: &JobDir, settings: hotend_settings::PrintSettings) -> SliceJob {
    std::fs::copy(
        fixture("cable_box_plate.3mf"),
        dir.path.join("input/cable_box_plate.3mf"),
    )
    .unwrap();
    let mut job = x2d_job(
        dir,
        "cable_box_plate.3mf",
        vec![filament(1, "pla-generic", "PLA", 1)],
    );
    job.arrange = false;
    job.extents = Vec::new();
    job.bed_type = Some("textured-pei".into());
    job.print_settings = Some(settings);
    job.nozzle_diameter_mm = Some(0.4);
    job
}

#[test]
#[ignore = "needs an installed Bambu Studio; run with `-- --ignored`"]
fn the_real_bambu_studio_fills_first_layer_gaps_at_the_wall_speed() {
    // The measurement behind the `Gap infill` feature of `profiles/bambu-gcode-facts.toml`
    // (18 November 2026, Linux build 02.09.01.70): the bundled example's first layer has gap
    // fill. With two plans whose wall and infill speeds differ, every gap fill move of the
    // first layer runs at the wall speed, never above it, and the proof passes.
    let test = "the_real_bambu_studio_fills_first_layer_gaps_at_the_wall_speed";
    let slicer = slicer();
    let Some(installation) = real_bambu_studio(test, &slicer) else {
        return;
    };
    for (name, settings, wall) in [
        ("calm", calm_thin_walled_settings(), 30.0),
        ("recipe", recipe_settings(), 20.0),
    ] {
        let dir = JobDir::new(&[]);
        let job = cable_box_job(&dir, settings.clone());
        let outcome = slicer.slice_with(&installation, &job);
        if outcome.is_err() {
            show(&dir);
        }
        let result = outcome.unwrap_or_else(|error| panic!("{name}: {}: {error}", error.code()));
        let output = dir.path.join(&result.output);
        keep(&output, &format!("cable-box-{name}.gcode.3mf"));
        let gcode = plate_gcode(&output);
        let gaps = first_layer_feeds(&gcode, "Gap infill");
        let walls = first_layer_feeds(&gcode, "Outer wall");
        let fill = first_layer_feeds(&gcode, "Bottom surface");
        let top = |feeds: &[f64]| feeds.iter().copied().fold(0.0_f64, f64::max);
        println!(
            "{name}: {:?} layers, {:?} g, {:?} s; layer 1 gap fill: {} moves up to {} mm/s, outer wall up to {} mm/s, bottom up to {} mm/s",
            result.layers,
            result.filament[0].grams,
            result.time_s,
            gaps.len(),
            top(&gaps),
            top(&walls),
            top(&fill)
        );
        assert!(!gaps.is_empty(), "{name}: the first layer has no gap fill");
        assert!(
            gaps.iter().all(|feed| (*feed - wall).abs() < 1e-6),
            "{name}: {gaps:?}"
        );
        assert!(
            top(&fill) > wall,
            "{name}: the infill speed must differ from the wall speed"
        );
        let codes = codes(&result.warnings);
        assert!(
            codes.contains(&"print_settings_proven"),
            "{name}: {codes:?}"
        );
    }
}

/// PETG (`petg-basic`) on the X2D through the core as the app does it, with the real program:
/// on the Textured PEI, High Temp and Engineering plates the box is built, prepared, planned,
/// sliced, passes the proof, is proposed, passes the G-code check and reaches the reviewed
/// proposal (nothing is confirmed or sent, the simulated printer's log stays empty); on the
/// Cool Plate the plan blocks it before the slicer runs.
///
/// The measurement behind `passed_through_zero` in `src/proof.rs` (30 November 2026, Linux
/// command line 02.09.01.70): the installed PETG profile holds 0 for the Cool Plate keys and
/// the real program writes that 0 into every PETG file, whatever the plate. Asserted here on
/// the files themselves.
#[tokio::test]
#[ignore = "needs an installed Bambu Studio and Hotend's Python environment; run with `-- --ignored`"]
async fn the_real_bambu_studio_slices_petg_on_every_plate_but_the_cool_plate() {
    use hotend_core::{
        Core, CoreConfig, DeliveryChoice, MemorySecretStore, PreviewsMode, SecretBackend, Settings,
    };
    let test = "the_real_bambu_studio_slices_petg_on_every_plate_but_the_cool_plate";
    let Some(installation) = real_bambu_studio(test, &slicer()) else {
        return;
    };
    let runtime = match hotend_core::PythonRuntime::discover().await {
        Ok(runtime) => runtime,
        Err(error) => panic!("{test} cannot run: no Python environment ({error})"),
    };
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(CoreConfig {
        data_dir: Some(tmp.path().join("data")),
        secrets: SecretBackend::Custom(std::sync::Arc::new(MemorySecretStore::default())),
        runtime: Some(runtime),
        ..CoreConfig::default()
    })
    .await
    .unwrap();
    hotend_slicer::install(&core, hotend_slicer::Programs::Installed).unwrap();
    let mut settings = Settings {
        printer_id: "bambu-x2d".into(),
        previews: PreviewsMode::HotendMade,
        ..Settings::default()
    };
    settings
        .slicer_executables
        .insert("bambu-studio".into(), installation.path.clone());
    settings.material.id = "petg-basic".into();
    settings.material.family = "PETG".into();
    let project = core.project_create("PETG box").await.unwrap().id;
    let model = include_str!("../../../python/tests/models/box.py");
    for plate in ["textured-pei", "high-temp", "engineering", "cool"] {
        settings.plate_type = Some(plate.into());
        core.settings_set(settings.clone()).await.unwrap();
        let built = core
            .model_build(&project, model, Default::default(), "")
            .await
            .unwrap();
        assert!(built.version.is_some(), "{:?}", built.result.error);
        let sliced = core.slice_run(&project, "demo-0.20mm", None).await;
        if plate == "cool" {
            // PLT-1: blocked by the plan, before the slicer runs.
            let error = sliced.unwrap_err().to_string();
            assert!(
                error.contains("PETG must not be printed on the Cool Plate"),
                "{error}"
            );
            continue;
        }
        let slice = sliced.unwrap_or_else(|error| panic!("{plate}: {error}"));
        let codes: Vec<&str> = slice
            .summary
            .warnings
            .iter()
            .map(|warning| warning.code.as_str())
            .collect();
        assert!(
            codes.contains(&"print_settings_proven"),
            "{plate}: {codes:?}"
        );
        let gcode = plate_gcode(&slice.output_path);
        let stated = |key: &str| {
            gcode
                .lines()
                .find_map(|line| line.strip_prefix(&format!("; {key} = ")))
                .map(str::to_owned)
        };
        // The measurement: the Cool Plate keys hold the profile's own 0 in every PETG file.
        assert_eq!(stated("cool_plate_temp").as_deref(), Some("0"), "{plate}");
        assert_eq!(
            stated("cool_plate_temp_initial_layer").as_deref(),
            Some("0"),
            "{plate}"
        );
        let job = core.print_propose(&project, "").await.unwrap();
        // The G-code check and the review: the file passes the check (its chamber cooling line
        // of the print, `M142 P1 R50 S55 U0 V0.5 O55`, is taken by the row held to PETG jobs)
        // and the reviewed proposal names PETG. A refusal is reported with its line. Nothing
        // is confirmed: the job is cancelled.
        let review = core
            .print_review(&job.id, DeliveryChoice::BambuConnect)
            .await
            .unwrap_or_else(|error| panic!("{plate}: the check refused the file: {error}"));
        assert!(
            review.review_text.contains("PETG"),
            "{plate}: {}",
            review.review_text
        );
        core.print_cancel(&job.id).await.unwrap();
        println!("{plate}: proven, proposed and checked; nothing sent");
    }
    assert!(core.simulated_printer_wire_log().is_empty());
}

/// PLA (`pla-generic` and `pla-basic`) on the X2D's High Temp and Engineering plates, through
/// the core as the app does it, with the real program: built, prepared, planned, sliced,
/// proven, proposed and checked, up to the reviewed proposal (nothing is confirmed or sent;
/// the simulated printer's log stays empty). The plate facts and the keymap proof of these
/// plates were first measured with PETG; this run is the PLA side. Every stop is collected
/// and reported with the pair it hit.
#[tokio::test]
#[ignore = "needs an installed Bambu Studio and Hotend's Python environment; run with `-- --ignored`"]
async fn the_real_bambu_studio_takes_pla_on_the_high_temp_and_engineering_plates_to_review() {
    use hotend_core::{
        Core, CoreConfig, DeliveryChoice, MemorySecretStore, PreviewsMode, SecretBackend, Settings,
    };
    let test = "the_real_bambu_studio_takes_pla_on_the_high_temp_and_engineering_plates_to_review";
    let Some(installation) = real_bambu_studio(test, &slicer()) else {
        return;
    };
    let runtime = match hotend_core::PythonRuntime::discover().await {
        Ok(runtime) => runtime,
        Err(error) => panic!("{test} cannot run: no Python environment ({error})"),
    };
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(CoreConfig {
        data_dir: Some(tmp.path().join("data")),
        secrets: SecretBackend::Custom(std::sync::Arc::new(MemorySecretStore::default())),
        runtime: Some(runtime),
        ..CoreConfig::default()
    })
    .await
    .unwrap();
    hotend_slicer::install(&core, hotend_slicer::Programs::Installed).unwrap();
    let mut settings = Settings {
        printer_id: "bambu-x2d".into(),
        previews: PreviewsMode::HotendMade,
        ..Settings::default()
    };
    settings
        .slicer_executables
        .insert("bambu-studio".into(), installation.path.clone());
    settings.material.family = "PLA".into();
    let project = core.project_create("PLA box").await.unwrap().id;
    let model = include_str!("../../../python/tests/models/box.py");
    let mut stops = Vec::new();
    for material in ["pla-generic", "pla-basic"] {
        for plate in ["high-temp", "engineering"] {
            settings.material.id = material.into();
            settings.plate_type = Some(plate.into());
            core.settings_set(settings.clone()).await.unwrap();
            let built = core
                .model_build(&project, model, Default::default(), "")
                .await
                .unwrap();
            assert!(built.version.is_some(), "{:?}", built.result.error);
            let slice = match core.slice_run(&project, "demo-0.20mm", None).await {
                Ok(slice) => slice,
                Err(error) => {
                    stops.push(format!("{material} on {plate}: slice: {error}"));
                    continue;
                }
            };
            let codes: Vec<&str> = slice
                .summary
                .warnings
                .iter()
                .map(|warning| warning.code.as_str())
                .collect();
            if !codes.contains(&"print_settings_proven") {
                stops.push(format!("{material} on {plate}: not proven: {codes:?}"));
                continue;
            }
            // The timeline holds the real slicer's proof as a step of its own, inside the
            // slice it belongs to: recorded just before it, no longer than it.
            {
                use hotend_core::store::StepKind;
                let timeline = core.timeline_get(&project).await.unwrap();
                let rows = &timeline.rows;
                let slice_at = rows
                    .iter()
                    .rposition(|row| row.kind == StepKind::Slice)
                    .unwrap();
                let (proof, slice_row) = (&rows[slice_at - 1], &rows[slice_at]);
                assert_eq!(proof.kind, StepKind::Proof, "{rows:#?}");
                assert!(slice_row.ok && proof.ok, "{rows:#?}");
                assert_eq!(proof.version, slice_row.version);
                assert!(
                    proof.duration_ms <= slice_row.duration_ms,
                    "{proof:?} longer than {slice_row:?}"
                );
            }
            let job = match core.print_propose(&project, "").await {
                Ok(job) => job,
                Err(error) => {
                    stops.push(format!("{material} on {plate}: proposal: {error}"));
                    continue;
                }
            };
            match core
                .print_review(&job.id, DeliveryChoice::BambuConnect)
                .await
            {
                Ok(review) => {
                    assert!(
                        review.review_text.contains("PLA"),
                        "{material} on {plate}: {}",
                        review.review_text
                    );
                    core.print_cancel(&job.id).await.unwrap();
                    println!("{material} on {plate}: proven, proposed and reviewed; nothing sent");
                }
                Err(error) => {
                    stops.push(format!("{material} on {plate}: review: {error}"));
                }
            }
        }
    }
    assert!(core.simulated_printer_wire_log().is_empty());
    assert!(stops.is_empty(), "stops:\n{}", stops.join("\n"));
}

/// Supports with the real program, through the core as the app does it (30 November 2026,
/// the measurement behind the support rows of the keymap and the support features of the
/// proof): PLA (`pla-generic`, `pla-basic`) and PETG on Textured PEI, for the phone dock, the
/// port-opening recipe, a shelf that hangs over its own base (supports everywhere), a ledge that
/// hangs over the bed only (supports on the bed only) and the snap-hook box laid on its side,
/// whose mating face rests on support. Each plan switches supports on; each file is sliced,
/// passes the proof (support material present, the support keys echoed), is proposed and
/// passes the G-code check to the reviewed proposal. Nothing is confirmed or sent; the
/// simulated printer's log stays empty. Every stop is collected with the pair it hit.
#[tokio::test]
#[ignore = "needs an installed Bambu Studio and Hotend's Python environment; run with `-- --ignored`"]
async fn the_real_bambu_studio_slices_with_supports_and_the_files_pass_to_review() {
    use hotend_core::{
        Core, CoreConfig, DeliveryChoice, MemorySecretStore, PreviewsMode, SecretBackend, Settings,
    };
    let test = "the_real_bambu_studio_slices_with_supports_and_the_files_pass_to_review";
    let Some(installation) = real_bambu_studio(test, &slicer()) else {
        return;
    };
    let runtime = match hotend_core::PythonRuntime::discover().await {
        Ok(runtime) => runtime,
        Err(error) => panic!("{test} cannot run: no Python environment ({error})"),
    };
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(CoreConfig {
        data_dir: Some(tmp.path().join("data")),
        secrets: SecretBackend::Custom(std::sync::Arc::new(MemorySecretStore::default())),
        runtime: Some(runtime),
        ..CoreConfig::default()
    })
    .await
    .unwrap();
    hotend_slicer::install(&core, hotend_slicer::Programs::Installed).unwrap();
    // Name, model, the side a part is laid on (part and direction), where supports stand.
    type Part<'a> = (&'a str, &'a str, Option<(&'a str, &'a str)>, &'a str);
    let parts: [Part; 5] = [
        (
            "phone dock",
            include_str!("../../../python/tests/models/phone_dock.py"),
            None,
            "everywhere",
        ),
        (
            "port opening",
            include_str!("../../../python/hotend_fit/recipes/port_opening.py"),
            None,
            "everywhere",
        ),
        (
            "shelf",
            include_str!("../../../python/tests/models/support_shelf.py"),
            None,
            "everywhere",
        ),
        (
            "ledge",
            include_str!("../../../python/tests/models/support_ledge.py"),
            None,
            "bed_only",
        ),
        (
            "snap-hook box on its side",
            include_str!("../../../python/hotend_fit/recipes/snap_hook_closure.py"),
            Some(("box", "+x")),
            "everywhere",
        ),
    ];
    let mut stops = Vec::new();
    for (material, family) in [
        ("pla-generic", "PLA"),
        ("pla-basic", "PLA"),
        ("petg-basic", "PETG"),
    ] {
        for (name, model, up, place) in parts {
            let mut settings = Settings {
                printer_id: "bambu-x2d".into(),
                previews: PreviewsMode::HotendMade,
                plate_type: Some("textured-pei".into()),
                ..Settings::default()
            };
            settings
                .slicer_executables
                .insert("bambu-studio".into(), installation.path.clone());
            settings.material.id = material.into();
            settings.material.family = family.into();
            core.settings_set(settings).await.unwrap();
            let project = core.project_create(name).await.unwrap().id;
            let built = core
                .model_build(&project, model, Default::default(), "")
                .await
                .unwrap();
            assert!(built.version.is_some(), "{name}: {:?}", built.result.error);
            if let Some((part, side)) = up {
                let mut options = hotend_core::PrepareOptions::default();
                options.orientations.insert(part.into(), side.into());
                core.prepare_run(&project, None, options).await.unwrap();
            }
            let plan = core.print_plan_get(&project, None, None).await.unwrap();
            if let Some(blocked) = &plan.blocked {
                stops.push(format!(
                    "{material}, {name}: plan: {}: {}",
                    blocked.code, blocked.sentence
                ));
                continue;
            }
            let value = |field: &str| {
                plan.decisions
                    .iter()
                    .find(|decision| decision.field == field)
                    .map(|decision| decision.value.clone())
            };
            assert_eq!(
                value("supports.enabled"),
                Some(serde_json::json!(true)),
                "{name}"
            );
            assert_eq!(
                value("supports.where"),
                Some(serde_json::json!(place)),
                "{name}"
            );
            let slice = match core.slice_run(&project, "demo-0.20mm", None).await {
                Ok(slice) => slice,
                Err(error) => {
                    stops.push(format!("{material}, {name}: slice: {error}"));
                    continue;
                }
            };
            let codes: Vec<&str> = slice
                .summary
                .warnings
                .iter()
                .map(|warning| warning.code.as_str())
                .collect();
            assert!(
                codes.contains(&"print_settings_proven"),
                "{name}: {codes:?}"
            );
            // Support material at the edge of the reach (a warning, never a stop): counted.
            let edge = slice
                .summary
                .warnings
                .iter()
                .find(|warning| warning.code == "supports_at_edge")
                .map_or("none", |warning| warning.message.as_str());
            println!("{material}, {name}: supports_at_edge: {edge}");
            let job = match core.print_propose(&project, "").await {
                Ok(job) => job,
                Err(error) => {
                    stops.push(format!("{material}, {name}: proposal: {error}"));
                    continue;
                }
            };
            match core
                .print_review(&job.id, DeliveryChoice::BambuConnect)
                .await
            {
                Ok(_) => {
                    core.print_cancel(&job.id).await.unwrap();
                    println!("{material}, {name}: supported, proven, reviewed; nothing sent");
                }
                Err(error) => stops.push(format!("{material}, {name}: review: {error}")),
            }
        }
    }
    assert!(core.simulated_printer_wire_log().is_empty());
    // One stop is known (30 November 2026): PETG on Textured PEI at level 1 (first layer bed
    // 75 C, the snap-hook box) would make the program write a Z trim of -0.003 mm, which the
    // G-code check refuses. The plan now blocks that plate before it is sliced
    // (`first_layer_bed_unmeasured`). It has nothing to do with supports; it is asserted here
    // so that any other stop, or this one going away, is seen.
    let known = |stop: &String| {
        stop.starts_with(
            "petg-basic, snap-hook box on its side: plan: first_layer_bed_unmeasured: ",
        ) && stop.contains("first-layer bed of 75 C")
    };
    let other: Vec<&String> = stops.iter().filter(|stop| !known(stop)).collect();
    assert!(other.is_empty(), "stops:\n{}", stops.join("\n"));
    assert_eq!(
        stops.len(),
        1,
        "the known PETG Z trim stop went away: {stops:?}"
    );
}

/// Tall parts (measured 30 November 2026): a plain block at the highest height measured without
/// the start routine's commands for tall parts that Hotend does not pass (143.8 mm at 0.20
/// mm layers) is sliced, proven, proposed and passes the G-code check to the reviewed proposal,
/// as every plate did before; at 144.0 mm the plan is blocked and the real program is not
/// started. Nothing is confirmed or sent.
#[tokio::test]
#[ignore = "needs an installed Bambu Studio and Hotend's Python environment; run with `-- --ignored`"]
async fn the_real_bambu_studio_takes_a_block_just_under_the_tall_height_to_review() {
    use hotend_core::{
        Core, CoreConfig, DeliveryChoice, MemorySecretStore, PreviewsMode, SecretBackend, Settings,
    };
    let test = "the_real_bambu_studio_takes_a_block_just_under_the_tall_height_to_review";
    let Some(installation) = real_bambu_studio(test, &slicer()) else {
        return;
    };
    let runtime = match hotend_core::PythonRuntime::discover().await {
        Ok(runtime) => runtime,
        Err(error) => panic!("{test} cannot run: no Python environment ({error})"),
    };
    let tmp = tempfile::tempdir().unwrap();
    let core = Core::open(CoreConfig {
        data_dir: Some(tmp.path().join("data")),
        secrets: SecretBackend::Custom(std::sync::Arc::new(MemorySecretStore::default())),
        runtime: Some(runtime),
        ..CoreConfig::default()
    })
    .await
    .unwrap();
    hotend_slicer::install(&core, hotend_slicer::Programs::Installed).unwrap();
    let mut settings = Settings {
        printer_id: "bambu-x2d".into(),
        previews: PreviewsMode::HotendMade,
        plate_type: Some("textured-pei".into()),
        ..Settings::default()
    };
    settings
        .slicer_executables
        .insert("bambu-studio".into(), installation.path.clone());
    settings.material.id = "pla-generic".into();
    settings.material.family = "PLA".into();
    core.settings_set(settings).await.unwrap();
    let model = include_str!("../../../python/tests/models/plain_block.py");
    let build = |height: f64| {
        let core = &core;
        async move {
            let project = core.project_create("tall block").await.unwrap().id;
            let params = std::collections::BTreeMap::from([("height".to_owned(), height)]);
            let built = core.model_build(&project, model, params, "").await.unwrap();
            assert!(built.version.is_some(), "{:?}", built.result.error);
            project
        }
    };
    // 143.8 mm: the reviewed proposal, with every verdict as before.
    let project = build(143.8).await;
    let plan = core.print_plan_get(&project, None, None).await.unwrap();
    assert!(plan.blocked.is_none(), "{:?}", plan.blocked);
    let slice = core.slice_run(&project, "demo-0.20mm", None).await.unwrap();
    let codes: Vec<&str> = slice
        .summary
        .warnings
        .iter()
        .map(|warning| warning.code.as_str())
        .collect();
    assert!(codes.contains(&"print_settings_proven"), "{codes:?}");
    let job = core.print_propose(&project, "").await.unwrap();
    core.print_review(&job.id, DeliveryChoice::BambuConnect)
        .await
        .unwrap();
    core.print_cancel(&job.id).await.unwrap();
    // 144.0 mm: blocked by the plan; the real program is not started.
    let tall = build(144.0).await;
    let plan = core.print_plan_get(&tall, None, None).await.unwrap();
    assert_eq!(plan.blocked.unwrap().code, "tall_part_unmeasured");
    let error = core
        .slice_run(&tall, "demo-0.20mm", None)
        .await
        .unwrap_err();
    match &error {
        hotend_core::CoreError::Slice(failure) => {
            assert_eq!(failure.code(), "tall_part_unmeasured", "{error}");
        }
        other => panic!("not a slice refusal: {other:?}"),
    }
    assert!(core.simulated_printer_wire_log().is_empty());
}
