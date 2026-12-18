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
/// The process's one confirmation authority, for the export of the TPU case to a temporary
/// folder (a local file; nothing is sent).
fn authority() -> &'static hotend_core::ConfirmationAuthority {
    static AUTHORITY: std::sync::OnceLock<hotend_core::ConfirmationAuthority> =
        std::sync::OnceLock::new();
    AUTHORITY.get_or_init(|| hotend_core::ConfirmationAuthority::take().expect("taken once"))
}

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
    flared_box_job(dir, 0.0)
}

/// [`shifted_box_job`] with the top pushed outwards by `flare` mm on every side, so that the
/// walls lean out.
fn flared_box_job(dir: &JobDir, flare: f64) -> SliceJob {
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
                let (y, rest) = rest.split_once("\" z=\"").unwrap();
                let (z, rest) = rest.split_once('"').unwrap();
                let [x, y, z]: [f64; 3] = [x, y, z].map(|text| text.parse().unwrap());
                let out = |value: f64, middle: f64| {
                    if z > 0.0 {
                        value + flare * (value - middle).signum()
                    } else {
                        value
                    }
                };
                moved.push_str(&format!(
                    "<vertex x=\"{}\" y=\"{}\" z=\"{z}\"{rest}",
                    out(x, 10.0) + SHIFT,
                    out(y, 15.0) + SHIFT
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
    job.extents[0].min = [SHIFT - flare, SHIFT - flare, 0.0];
    job.extents[0].max = [SHIFT + flare + 20.0, SHIFT + flare + 30.0, 10.0];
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
        ("bridge_speed", "50,50,50,50,100,100"),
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
    // The bridge speed the main nozzle prints with is the installed 50 (the Bowden entries of
    // 200 were lowered to 100), and the file has no wall line over nothing.
    let gcode = plate_gcode(&output);
    assert_eq!(stated_settings(&gcode)["bridge_speed"], "50,50");
    assert!(later_feeds(&gcode, "Overhang wall").is_empty());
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
    line_feeds(gcode.split("; CHANGE_LAYER").nth(1).unwrap_or(""), feature)
}

/// The feed rates of the moves that lay a line of `feature` in `layer`.
fn line_feeds(layer: &str, feature: &str) -> Vec<f64> {
    let (mut current, mut feed, mut feeds) = (None::<&str>, None::<f64>, Vec::new());
    for line in layer.lines() {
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

/// The placed box in Generic TPU from the outside holder, on the Textured PEI plate. `flare`
/// leans its walls out ([`flared_box_job`]).
fn tpu_job(dir: &JobDir, flare: f64, settings: hotend_settings::PrintSettings) -> SliceJob {
    let mut job = flared_box_job(dir, flare);
    job.filaments = vec![filament(1, "tpu-generic", "TPU", 1)];
    job.bed_type = Some("textured-pei".into());
    job.print_settings = Some(settings);
    job.nozzle_diameter_mm = Some(0.4);
    job
}

/// The setting lines of a G-code's settings block, by key.
fn stated_settings(gcode: &str) -> std::collections::BTreeMap<String, String> {
    let block = gcode
        .split("; CONFIG_BLOCK_START")
        .nth(1)
        .and_then(|rest| rest.split("; CONFIG_BLOCK_END").next())
        .unwrap();
    block
        .lines()
        .filter_map(|line| line.strip_prefix("; ")?.split_once(" = "))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

/// The feed rates (mm/s) of the moves that lay a line of `feature` after the first layer.
fn later_feeds(gcode: &str, feature: &str) -> Vec<f64> {
    gcode
        .split("; CHANGE_LAYER")
        .skip(2)
        .flat_map(|layer| line_feeds(layer, feature))
        .collect()
}

fn slowest_and_fastest(feeds: &[f64]) -> (f64, f64) {
    assert!(!feeds.is_empty());
    feeds
        .iter()
        .fold((f64::INFINITY, 0.0), |(low, high), feed| {
            (low.min(*feed), high.max(*feed))
        })
}

/// Generic TPU on the placed box from the outside holder, Textured PEI, with the real program:
/// the outer wall at most 30 mm/s, leaning walls included.
///
/// - Upright walls (measured 1 December 2026): with the plan's limit every outer wall move
///   after layer 1 runs at 30 mm/s, the file states `outer_wall_speed` and `overhang_2_4_speed`
///   at 30 and nothing else changes against the same plan without the limit; the proof passes
///   fact by fact; the start routine carries the two TPU detection lines and not the PLA and
///   PETG ones, and the G-code check passes the file and lists the two lines under the TPU
///   sentence.
/// - Walls leaning out 27 and 37 degrees: with the limit on overhangs too (the plan) every
///   outer wall move runs at 30 mm/s and the proof passes; at 27 degrees with the overhang
///   decision taken out of the same settings the slicer runs the leaning wall at its own
///   overhang speed and the proof refuses the file (`outer_wall_too_fast`).
#[test]
#[ignore = "needs an installed Bambu Studio; run with `-- --ignored`"]
fn the_real_bambu_studio_holds_generic_tpu_outer_walls_to_the_limit_leaning_walls_included() {
    use hotend_printer::lint::lint_gcode;
    use hotend_printer::{DeclaredFilament, DeclaredJob, Profiles, Section};
    let test =
        "the_real_bambu_studio_holds_generic_tpu_outer_walls_to_the_limit_leaning_walls_included";
    let slicer = slicer();
    let Some(installation) = real_bambu_studio(test, &slicer) else {
        return;
    };
    let slice = |flare: f64, name: &str, settings: hotend_settings::PrintSettings| {
        let dir = JobDir::new(&[]);
        let job = tpu_job(&dir, flare, settings);
        let outcome = slicer.slice_with(&installation, &job);
        if outcome.is_err() {
            show(&dir);
        }
        let result = outcome.unwrap_or_else(|error| panic!("{name}: {}: {error}", error.code()));
        let output = dir.path.join(&result.output);
        keep(&output, &format!("tpu-{name}-{flare}.gcode.3mf"));
        assert!(codes(&result.warnings).contains(&"print_settings_proven"));
        let gcode = plate_gcode(&output);
        (result, output, gcode, dir)
    };
    let settings = tpu_settings();

    // Upright walls, with and without the plan's limit.
    let (limited, output, with, _kept) = slice(0.0, "limit", settings.clone());
    let (stock, _, without, _) = slice(0.0, "no-limit", tpu_settings_without_the_outer_wall_cap());
    let (stated, other) = (stated_settings(&with), stated_settings(&without));
    assert_eq!(stated["outer_wall_speed"], "30,30");
    assert_eq!(stated["overhang_2_4_speed"], "30,30");
    assert_eq!(other["outer_wall_speed"], "200,50");
    assert_eq!(other["overhang_2_4_speed"], "50,50");
    let mut differing: Vec<&String> = stated
        .keys()
        .chain(other.keys())
        .filter(|key| stated.get(*key) != other.get(*key))
        .collect();
    differing.sort();
    differing.dedup();
    assert_eq!(
        differing,
        ["bridge_speed", "outer_wall_speed", "overhang_2_4_speed"]
    );
    assert_eq!(stated["bridge_speed"], "30,30");
    assert_eq!(other["bridge_speed"], "50,50");
    assert_eq!(
        (limited.layers, limited.filament[0].grams),
        (stock.layers, stock.filament[0].grams)
    );
    let (low, high) = slowest_and_fastest(&later_feeds(&with, "Outer wall"));
    let (_, stock_high) = slowest_and_fastest(&later_feeds(&without, "Outer wall"));
    println!(
        "upright: outer wall after layer 1 from {low} to {high} mm/s; without the limit up to {stock_high} mm/s"
    );
    assert!(
        (low - 30.0).abs() < 1e-6 && (high - 30.0).abs() < 1e-6,
        "{low} {high}"
    );
    assert!(stock_high > 30.5, "{stock_high}");

    // The file as delivered: one filament on the main nozzle, the bed of the plan, the proof
    // fact by fact.
    assert_eq!(limited.filament.len(), 1);
    assert_eq!(limited.filament[0].nozzle_id, 1);
    let bed = limited.bed.as_ref().unwrap();
    println!("bed: {} {:?}", bed.id, bed.temperature_c);
    assert_eq!(bed.id, "textured-pei");
    let expected = hotend_slicer::proof::Expected::for_settings(&settings, None).unwrap();
    let report = hotend_slicer::proof::check_sliced_file(&output, 1, &expected).unwrap();
    assert!(report.passed(), "{}", report.sentence());
    let fact = |id: &str| {
        let fact = report.facts.iter().find(|fact| fact.id == id).unwrap();
        assert!(fact.ok, "{id}: {fact:?}");
        (fact.asked, fact.measured)
    };
    assert_eq!(fact("outer_wall_speed"), (Some(30.0), Some(30.0)));
    assert_eq!(fact("part_fan_first_layer"), (Some(0.0), Some(0.0)));
    assert_eq!(fact("aux_fans_first_layer"), (Some(0.0), Some(0.0)));
    for id in [
        "bed_first_layer",
        "bed_layer_3",
        "first_layer_wall_speed",
        "first_layer_fill_speed",
        "first_layer_height",
        "second_layer_height",
    ] {
        println!("{id}: {:?}", fact(id));
    }

    // The start routine's two detection lines are the TPU ones, and the check passes them for
    // a TPU job only, under the one sentence.
    let start = with
        .split("MACHINE_START_GCODE_END")
        .next()
        .unwrap_or_default();
    let detection: Vec<String> = start
        .lines()
        .map(|line| line.split(';').next().unwrap_or("").trim().to_owned())
        .filter(|command| command.starts_with("M1015.3") || command.starts_with("M1015.4"))
        .collect();
    assert_eq!(detection, ["M1015.3 S1 H0.4", "M1015.4 S0 K0 H0.4"]);
    let profiles = Profiles::builtin().unwrap();
    let x2d = profiles.printer("bambu-x2d").unwrap();
    let job = |family: &str| DeclaredJob {
        plate: 1,
        plate_type: "Textured PEI Plate".to_owned(),
        filaments: vec![DeclaredFilament {
            slot: 1,
            material: family.to_owned(),
            nozzle: 1,
            nozzle_diameter_mm: 0.4,
        }],
    };
    let report = lint_gcode(with.as_bytes(), &job("TPU"), &x2d, u64::MAX).unwrap();
    assert!(report.passed(), "{:?}", report.findings);
    let noted: Vec<(&str, Section, bool)> = report
        .stats
        .noted
        .iter()
        .map(|used| (used.command.as_str(), used.section, used.note.is_some()))
        .collect();
    assert_eq!(
        noted,
        [
            ("M1015.3 S1 H0.4", Section::Start, true),
            ("M1015.4 S0 K0 H0.4", Section::Start, true),
            ("M142 P1 R30 S40 U0.7 V1.0 O45", Section::Body, false)
        ]
    );
    // The same file checked as a PLA job: the printer is told TPU, the TPU nozzle
    // temperatures are above PLA's, and the two detection lines are TPU's (measured on the
    // kept file, 1 December 2026).
    let as_pla = lint_gcode(with.as_bytes(), &job("PLA"), &x2d, u64::MAX).unwrap();
    let pla_errors: Vec<&str> = as_pla
        .findings
        .iter()
        .filter(|finding| finding.severity == hotend_printer::Severity::Error)
        .map(|finding| finding.code)
        .collect();
    assert_eq!(
        pla_errors,
        [
            "filament_mismatch",
            "temperature_over_limit",
            "temperature_over_limit",
            "filament_mismatch",
            "filament_mismatch",
            "filament_mismatch",
            "filament_mismatch",
            "unexpected_parameters",
            "value_out_of_range"
        ]
    );

    // Walls that lean out: held to 30 by the limit on overhangs.
    for flare in [5.0, 7.5] {
        let (_, _, gcode, _) = slice(flare, "limit", settings.clone());
        let (low, high) = slowest_and_fastest(&later_feeds(&gcode, "Outer wall"));
        println!("flare {flare}: outer wall after layer 1 from {low} to {high} mm/s");
        assert!((high - 30.0).abs() < 1e-6, "{high}");
        // No wall line over nothing on these walls (measured 1 December 2026).
        let over_nothing = later_feeds(&gcode, "Overhang wall");
        assert!(over_nothing.is_empty(), "{over_nothing:?}");
        assert_eq!(stated_settings(&gcode)["overhang_2_4_speed"], "30,30");
    }
    // Without the decision on overhangs: the slicer's own overhang speed, refused by the proof.
    let dir = JobDir::new(&[]);
    let job = tpu_job(&dir, 5.0, tpu_settings_without_the_overhang_limit());
    let error = slicer.slice_with(&installation, &job).unwrap_err();
    println!(
        "flare 5 without the limit on overhangs: {}: {error}",
        error.code()
    );
    assert_eq!(error.code(), "outer_wall_too_fast", "{error}");
}

/// The outer wall of a sliced file after its first layer, measured from the commands: how
/// much of its length runs at most at `limit` mm/s, on which layers it runs faster, its top
/// speed and its top volumetric flow; and the size of what is printed (every extruding move
/// of a named feature but the brim and the skirt).
#[derive(Debug)]
struct OuterWall {
    length_mm: f64,
    within_mm: f64,
    faster_layers: Vec<usize>,
    top_speed: f64,
    top_flow: f64,
    size: (f64, f64, f64),
}

fn outer_wall_after_first_layer(gcode: &str, limit: f64) -> OuterWall {
    // 1.75 mm filament: mm3 of plastic per mm of E.
    let area = std::f64::consts::PI * 0.875 * 0.875;
    let (mut x, mut y, mut z) = (0.0_f64, 0.0_f64, 0.0_f64);
    let mut feed = None::<f64>;
    let mut wall = OuterWall {
        length_mm: 0.0,
        within_mm: 0.0,
        faster_layers: Vec::new(),
        top_speed: 0.0,
        top_flow: 0.0,
        size: (0.0, 0.0, 0.0),
    };
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 3]);
    // The flow is read per run of consecutive outer wall moves at one feed (E and length
    // summed over the run), not per move: one very short move would read far too high.
    let mut run: Option<(f64, f64, f64)> = None;
    let flush = |run: &mut Option<(f64, f64, f64)>, top: &mut f64| {
        if let Some((speed, e, length)) = run.take()
            && length > 0.0
        {
            *top = top.max(e * area * speed / length);
        }
    };
    for (index, layer) in gcode.split("; CHANGE_LAYER").enumerate().skip(1) {
        flush(&mut run, &mut wall.top_flow);
        let mut current = None::<String>;
        for line in layer.lines() {
            if let Some(name) = line.strip_prefix("; FEATURE: ") {
                current = Some(name.trim().to_owned());
                flush(&mut run, &mut wall.top_flow);
                continue;
            }
            let code = line.split(';').next().unwrap_or("").trim();
            let arc = code.starts_with("G2 ") || code.starts_with("G3 ");
            if !(code.starts_with("G1 ") || code.starts_with("G0 ") || arc) {
                continue;
            }
            let word = |letter: char| {
                code.split_whitespace()
                    .skip(1)
                    .find_map(|word| word.strip_prefix(letter))
                    .and_then(|value| value.parse::<f64>().ok())
            };
            if let Some(f) = word('F') {
                feed = Some(f / 60.0);
            }
            let (nx, ny) = (word('X').unwrap_or(x), word('Y').unwrap_or(y));
            if let Some(nz) = word('Z') {
                z = nz;
            }
            let length = if arc {
                let (cx, cy) = (x + word('I').unwrap_or(0.0), y + word('J').unwrap_or(0.0));
                let radius = (x - cx).hypot(y - cy);
                let (start, end) = ((y - cy).atan2(x - cx), (ny - cy).atan2(nx - cx));
                let tau = std::f64::consts::TAU;
                let mut sweep = if code.starts_with("G2 ") {
                    start - end
                } else {
                    end - start
                };
                sweep = sweep.rem_euclid(tau);
                if sweep < 1e-9 {
                    sweep = tau;
                }
                radius * sweep
            } else {
                (nx - x).hypot(ny - y)
            };
            let extruded = word('E').filter(|e| *e > 0.0);
            let on_the_wall = extruded.is_some()
                && length > 0.0
                && index >= 2
                && current.as_deref() == Some("Outer wall");
            if !on_the_wall {
                flush(&mut run, &mut wall.top_flow);
            }
            if let (Some(e), Some(feature)) = (extruded, current.as_deref()) {
                if length > 0.0 && !feature.contains("Brim") && !feature.contains("Skirt") {
                    low = [low[0].min(x.min(nx)), low[1].min(y.min(ny))];
                    high = [
                        high[0].max(x.max(nx)),
                        high[1].max(y.max(ny)),
                        high[2].max(z),
                    ];
                }
                if feature == "Outer wall" && index >= 2 && length > 0.0 {
                    let speed = feed.unwrap_or(f64::NAN);
                    wall.length_mm += length;
                    if speed <= limit + 1e-6 {
                        wall.within_mm += length;
                    } else if !wall.faster_layers.contains(&index) {
                        wall.faster_layers.push(index);
                    }
                    wall.top_speed = wall.top_speed.max(speed);
                    match &mut run {
                        Some((feed, e_sum, length_sum)) if (*feed - speed).abs() < 1e-9 => {
                            *e_sum += e;
                            *length_sum += length;
                        }
                        _ => {
                            flush(&mut run, &mut wall.top_flow);
                            run = Some((speed, e, length));
                        }
                    }
                }
            }
            (x, y) = (nx, ny);
        }
    }
    flush(&mut run, &mut wall.top_flow);
    wall.size = (high[0] - low[0], high[1] - low[1], high[2]);
    wall
}

/// Layer numbers as ranges: `[2, 3, 4, 30]` is "2 to 4, 30".
fn ranges(layers: &[usize]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut index = 0;
    while index < layers.len() {
        let start = layers[index];
        let mut end = start;
        while index + 1 < layers.len() && layers[index + 1] == end + 1 {
            index += 1;
            end = layers[index];
        }
        out.push(if end == start {
            start.to_string()
        } else {
            format!("{start} to {end}")
        });
        index += 1;
    }
    out.join(", ")
}

/// The sample phone case in Generic TPU from the outside holder, through the core as the app does
/// it: build, prepare, plan, slice with the real program, propose, review. Nothing is
/// confirmed or delivered, and no printer is asked anything.
#[tokio::test]
#[ignore = "needs an installed Bambu Studio and Hotend's Python environment; run with `-- --ignored`"]
async fn the_phone_case_in_tpu_is_sliced_by_the_real_bambu_studio_through_the_core() {
    use hotend_core::DeliveryChoice;
    let test = "the_phone_case_in_tpu_is_sliced_by_the_real_bambu_studio_through_the_core";
    let Some(installation) = real_bambu_studio(test, &slicer()) else {
        return;
    };
    let Some((_tmp, core)) = tpu_core(test, hotend_slicer::Programs::Installed, |settings| {
        settings
            .slicer_executables
            .insert("bambu-studio".into(), installation.path.clone());
    })
    .await
    else {
        return;
    };
    let case = phone_case(&core).await;
    for warning in &case.slice.summary.warnings {
        println!("warning {}: {}", warning.code, warning.message);
    }
    assert_eq!(
        case.slice.summary.slicer.version, "02.09.01.70",
        "the version the settings were measured with"
    );
    // The slice is used only when the proof of the plan passed, and says so.
    let warning = |code: &str| {
        case.slice
            .summary
            .warnings
            .iter()
            .find(|warning| warning.code == code)
            .unwrap_or_else(|| panic!("no `{code}`"))
            .message
            .clone()
    };
    assert!(warning("print_settings_proven").contains("states every print setting"));
    assert!(warning("profile_overrides").contains("outer_wall_speed = 30"));
    let bed = case.slice.summary.bed.as_ref().unwrap();
    assert_eq!(
        (bed.plate_type.as_str(), bed.temperature_c),
        ("Textured PEI Plate", Some(40.0))
    );
    assert_eq!(case.slice.summary.filament[0].nozzle_id, 1);

    // What the outer wall limit does on this case (docs/PRINT_SETTINGS.md): every outer wall
    // move after layer 1 at 30 mm/s at most, leaning walls included.
    let gcode = plate_gcode(&case.slice.output_path);
    let wall = outer_wall_after_first_layer(&gcode, 30.0);
    println!(
        "outer wall after layer 1: {:.1} of {:.1} mm ({:.1} %) at 30 mm/s or less; faster on \
         layers {}; top speed {:.2} mm/s, top flow {:.2} mm3/s; printed size {:.2} x {:.2} x \
         {:.2} mm",
        wall.within_mm,
        wall.length_mm,
        100.0 * wall.within_mm / wall.length_mm,
        ranges(&wall.faster_layers),
        wall.top_speed,
        wall.top_flow,
        wall.size.0,
        wall.size.1,
        wall.size.2
    );
    assert!(
        wall.faster_layers.is_empty(),
        "{}",
        ranges(&wall.faster_layers)
    );
    assert!(wall.top_speed <= 30.0 + 1e-6, "{}", wall.top_speed);
    // The slicer's wall lines over nothing (`Overhang wall`, 20 in the case) are held to the
    // same limit through `bridge_speed` (measured 1 December 2026: 39.3 mm/s without it).
    let over_nothing = later_feeds(&gcode, "Overhang wall");
    println!(
        "overhang wall after layer 1: {} moves, up to {:?} mm/s",
        over_nothing.len(),
        over_nothing
            .iter()
            .cloned()
            .fold(None, |top: Option<f64>, feed| Some(
                top.map_or(feed, |top| top.max(feed))
            ))
    );
    assert!(!over_nothing.is_empty());
    assert!(
        over_nothing.iter().all(|feed| *feed <= 30.0 + 1e-6),
        "{over_nothing:?}"
    );
    assert_eq!(stated_settings(&gcode)["bridge_speed"], "30,30");
    let stated = stated_settings(&gcode);
    let allowed: f64 = stated["filament_max_volumetric_speed"]
        .split(',')
        .map(|value| value.parse::<f64>().unwrap())
        .fold(f64::INFINITY, f64::min);
    assert!(wall.top_flow <= allowed, "{} > {allowed}", wall.top_flow);
    // The case as modelled at its defaults is 83.3 x 133.45 x 13.24 mm (the model's
    // bounding box); what is printed lies within 0.6 mm of that, in any order on the plate.
    let mut printed = [wall.size.0, wall.size.1, wall.size.2];
    printed.sort_by(f64::total_cmp);
    for (got, modelled) in printed.iter().zip([13.24, 83.3, 133.45]) {
        assert!((got - modelled).abs() <= 0.6, "{printed:?}");
    }

    // The review: the check passes the file; it lists the two TPU lines under the TPU sentence
    // once, and the plan's note on the unstated hardness once.
    let job = core
        .print_propose(&case.project, None, "", None)
        .await
        .unwrap();
    let review = core
        .print_review(&job.id, DeliveryChoice::BambuConnect)
        .await
        .unwrap_or_else(|error| panic!("review: {error}"));
    let sentence = "For TPU the printer's start routine switches its clog detection on and its \
                    check for printing without filament off (the routine's own description). \
                    Hotend lets exactly these two lines through for TPU and nowhere else.";
    assert_eq!(
        review.review_text.matches(sentence).count(),
        1,
        "{}",
        review.review_text
    );
    for line in [
        "    M1015.3 S1 H0.4, once in the start routine: clog detection on, for TPU; H is the nozzle size.",
        "    M1015.4 S0 K0 H0.4, once in the start routine: detection of printing without filament off, for TPU; H is the nozzle size.",
    ] {
        assert_eq!(review.review_text.matches(line).count(), 1, "{line}");
    }
    let hardness: Vec<&str> = review
        .warnings
        .iter()
        .filter(|warning| warning.code == "flexible_hardness_unstated")
        .map(|warning| warning.message.as_str())
        .collect();
    assert_eq!(
        hardness,
        [
            "This TPU profile is meant for TPU of about 95A; softer TPU (90A, 85A) is not supported yet."
        ]
    );
    core.print_cancel(&job.id).await.unwrap();

    // Exported to a temporary folder (a local file; nothing is sent to a printer): the audit
    // entry of the delivery names the three lines the check let through for TPU only.
    let out = tempfile::tempdir().unwrap();
    let job = core
        .print_propose(&case.project, None, "export", None)
        .await
        .unwrap();
    let delivery = DeliveryChoice::ExportToFolder {
        folder: out.path().to_path_buf(),
    };
    let review = core.print_review(&job.id, delivery).await.unwrap();
    let exported = core
        .print_confirm(authority(), &job.id, &review.review_text)
        .await
        .unwrap();
    assert_eq!(exported.status, "exported");
    let entry = core
        .audit_log(Some(&case.project), 50)
        .await
        .unwrap()
        .into_iter()
        .find(|entry| entry.name == "exported")
        .expect("the export is audited");
    assert_eq!(
        entry.detail["family_lines"],
        serde_json::json!([
            "M1015.3 S1 H0.4 (the start routine)",
            "M1015.4 S0 K0 H0.4 (the start routine)",
            "M142 P1 R30 S40 U0.7 V1.0 O45 (the print itself)"
        ])
    );
    assert!(core.simulated_printer_wire_log().is_empty());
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
            .model_build(&project, None, model, Default::default(), "")
            .await
            .unwrap();
        assert!(built.version.is_some(), "{:?}", built.result.error);
        let sliced = core
            .slice_run(&project, None, "demo-0.20mm", None, None)
            .await;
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
        let job = core.print_propose(&project, None, "", None).await.unwrap();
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
                .model_build(&project, None, model, Default::default(), "")
                .await
                .unwrap();
            assert!(built.version.is_some(), "{:?}", built.result.error);
            let slice = match core
                .slice_run(&project, None, "demo-0.20mm", None, None)
                .await
            {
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
            let job = match core.print_propose(&project, None, "", None).await {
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
                .model_build(&project, None, model, Default::default(), "")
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
            let slice = match core
                .slice_run(&project, None, "demo-0.20mm", None, None)
                .await
            {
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
            let job = match core.print_propose(&project, None, "", None).await {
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
            let built = core
                .model_build(&project, None, model, params, "")
                .await
                .unwrap();
            assert!(built.version.is_some(), "{:?}", built.result.error);
            project
        }
    };
    // 143.8 mm: the reviewed proposal, with every verdict as before.
    let project = build(143.8).await;
    let plan = core.print_plan_get(&project, None, None).await.unwrap();
    assert!(plan.blocked.is_none(), "{:?}", plan.blocked);
    let slice = core
        .slice_run(&project, None, "demo-0.20mm", None, None)
        .await
        .unwrap();
    let codes: Vec<&str> = slice
        .summary
        .warnings
        .iter()
        .map(|warning| warning.code.as_str())
        .collect();
    assert!(codes.contains(&"print_settings_proven"), "{codes:?}");
    let job = core.print_propose(&project, None, "", None).await.unwrap();
    core.print_review(&job.id, DeliveryChoice::BambuConnect)
        .await
        .unwrap();
    core.print_cancel(&job.id).await.unwrap();
    // The automatic pose can turn the block down. Pin it upright to test the
    // refusal at 144.0 mm before the real program starts.
    let tall = build(144.0).await;
    let mut upright = hotend_core::PrepareOptions::default();
    upright.orientations.insert("block".into(), "+z".into());
    core.prepare_run(&tall, None, upright).await.unwrap();
    let plan = core.print_plan_get(&tall, None, None).await.unwrap();
    assert_eq!(plan.blocked.unwrap().code, "tall_part_unmeasured");
    let error = core
        .slice_run(&tall, None, "demo-0.20mm", None, None)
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

/// Generic TPU at level 2 (measured 1 December 2026): the plain block of 30 x 30 x 130 mm (very
/// slender) on Textured PEI from the outside holder, through the core as the app does it. The
/// plan asks level 2, a first layer of 0.25 mm, the outer wall and its overhangs at 30 mm/s,
/// accelerations of 4000 and 2000 mm/s2 and a bed of 40 C; the real program slices it, the
/// proof passes, and the commands show the heights and limits. Nothing is proposed or sent.
#[tokio::test]
#[ignore = "needs an installed Bambu Studio and Hotend's Python environment; run with `-- --ignored`"]
async fn a_slender_generic_tpu_block_at_level_2_is_sliced_and_proven() {
    let test = "a_slender_generic_tpu_block_at_level_2_is_sliced_and_proven";
    let Some(installation) = real_bambu_studio(test, &slicer()) else {
        return;
    };
    let Some((_tmp, core)) = tpu_core(test, hotend_slicer::Programs::Installed, |settings| {
        settings
            .slicer_executables
            .insert("bambu-studio".into(), installation.path.clone());
    })
    .await
    else {
        return;
    };
    let model = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../python/tests/models/plain_block.py"),
    )
    .unwrap();
    let project = core.project_create("slender TPU").await.unwrap().id;
    let params =
        std::collections::BTreeMap::from([("side".to_owned(), 30.0), ("height".to_owned(), 130.0)]);
    let built = core
        .model_build(&project, None, &model, params, "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);
    core.prepare_run(&project, None, Default::default())
        .await
        .unwrap();
    let plan = core.print_plan_get(&project, None, None).await.unwrap();
    assert!(plan.blocked.is_none(), "{:?}", plan.blocked);
    let decision = |field: &str| {
        plan.decisions
            .iter()
            .find(|decision| serde_json::json!(decision)["field"] == field)
            .map(|decision| serde_json::json!(decision)["value"].clone())
            .unwrap_or_else(|| panic!("no decision on {field}"))
    };
    for (field, value) in [
        ("adhesion.level", serde_json::json!(2)),
        ("first_layer.height_mm", serde_json::json!(0.25)),
        ("motion.outer_wall_speed_cap_mm_s", serde_json::json!(30)),
        ("motion.overhang_wall_speed_cap_mm_s", serde_json::json!(30)),
        ("motion.accel_cap_mm_s2", serde_json::json!(4000)),
        ("motion.outer_wall_accel_cap_mm_s2", serde_json::json!(2000)),
        ("first_layer.bed_c", serde_json::json!(40)),
        ("layers.bed_c", serde_json::json!(40)),
    ] {
        assert_eq!(decision(field), value, "{field}");
    }
    let slice = core
        .slice_run(&project, None, "demo-0.20mm", None, None)
        .await
        .unwrap_or_else(|error| panic!("the block was not sliced: {error}"));
    assert!(
        slice
            .summary
            .warnings
            .iter()
            .any(|warning| warning.code == "print_settings_proven")
    );
    let gcode = plate_gcode(&slice.output_path);
    let stated = stated_settings(&gcode);
    for (key, value) in [
        ("initial_layer_print_height", "0.25"),
        ("outer_wall_speed", "30,30"),
        ("overhang_2_4_speed", "30,30"),
        ("default_acceleration", "4000,1000"),
        ("outer_wall_acceleration", "2000,1000"),
        ("textured_plate_temp_initial_layer", "40"),
        ("textured_plate_temp", "40"),
        ("bridge_speed", "30,30"),
    ] {
        assert_eq!(stated[key], value, "{key}");
    }
    let (low, high) = slowest_and_fastest(&later_feeds(&gcode, "Outer wall"));
    assert!(
        (low - 30.0).abs() < 1e-6 && (high - 30.0).abs() < 1e-6,
        "{low} {high}"
    );
    assert!(core.simulated_printer_wire_log().is_empty());
}

/// The print summary of a real slice, through the core as the window reads it (`version_get`):
/// the plain block in Generic PLA on Textured PEI, sliced by the real program with Hotend's
/// settings and proven. The rows carry the sliced file's own figures (print time in hours and
/// minutes, filament per slot, the layer count its header states), the plan's heights and
/// adhesion as planned, and the proof as passed; no row names a slicer key of the keymap or a
/// preset. Nothing is proposed or sent.
#[tokio::test]
#[ignore = "needs an installed Bambu Studio and Hotend's Python environment; run with `-- --ignored`"]
async fn the_print_summary_of_a_real_slice_carries_the_files_own_figures() {
    use hotend_core::{Core, CoreConfig, MemorySecretStore, SecretBackend, Settings};
    let test = "the_print_summary_of_a_real_slice_carries_the_files_own_figures";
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
        plate_type: Some("textured-pei".into()),
        ..Settings::default()
    };
    settings
        .slicer_executables
        .insert("bambu-studio".into(), installation.path.clone());
    settings.material.id = "pla-generic".into();
    settings.material.family = "PLA".into();
    settings.spool.slot = "1".into();
    core.settings_set(settings).await.unwrap();
    let model = include_str!("../../../python/tests/models/plain_block.py");
    let project = core.project_create("summary block").await.unwrap().id;
    let built = core
        .model_build(&project, None, model, Default::default(), "")
        .await
        .unwrap();
    let version = built.version.unwrap().number;
    // Not sliced yet: the verdict, then the row that says so.
    let before = core
        .version_get(&project, version)
        .await
        .unwrap()
        .print_rows
        .unwrap();
    assert_eq!(
        before.kind,
        hotend_core::modeling::summary_text::PrintRowsKind::Verdict
    );
    assert_eq!(before.rows.last().unwrap().key, "no_slice");

    let slice = core
        .slice_run(&project, None, "demo-0.20mm", None, None)
        .await
        .unwrap_or_else(|error| panic!("the block was not sliced: {error}"));
    let summary = &slice.summary;
    assert!(
        summary
            .warnings
            .iter()
            .any(|warning| warning.code == "print_settings_proven")
    );
    let shown = core
        .version_get(&project, version)
        .await
        .unwrap()
        .print_rows
        .unwrap();
    assert_eq!(
        shown.kind,
        hotend_core::modeling::summary_text::PrintRowsKind::Summary
    );
    let rows = shown.rows;
    assert_eq!(rows, slice.summary_rows);
    let text = |key: &str| {
        rows.iter()
            .find(|row| row.key == key)
            .map(|row| row.text.clone())
            .unwrap_or_else(|| panic!("no row {key}: {rows:?}"))
    };
    println!(
        "{}",
        rows.iter()
            .map(|row| row.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );

    // The file's own figures: the layer count of its header, and the time and filament the
    // parser read from it.
    let gcode = plate_gcode(&slice.output_path);
    let header_layers: u32 = gcode
        .lines()
        .find_map(|line| line.strip_prefix("; total layer number: "))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(header_layers, summary.layers);
    assert_eq!(
        text("plate:1:what"),
        "Plate 1 of 1: on the Textured PEI plate, in Generic PLA."
    );
    assert_eq!(
        text("plate:1:time"),
        format!(
            "Print time {}, the slicer's own figure for the sliced file.",
            hotend_core::modeling::summary_text::duration_words(summary.time_s)
        )
    );
    let two = |value: f64| {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    for use_ in &summary.filament {
        assert_eq!(
            text(&format!("plate:1:filament:{}", use_.slot)),
            format!(
                "Filament from slot {}: {} m, {} g, as the sliced file states.",
                use_.slot,
                two(use_.metres),
                two(use_.grams)
            )
        );
    }
    // The heights of the plan, which the proof held the file to: the plan's first layer, or
    // the rule data's baseline where the plan leaves it to the baseline.
    let plan = core.print_plan_get(&project, None, None).await.unwrap();
    let first = plan
        .decisions
        .iter()
        .find(|decision| decision.field == "first_layer.height_mm")
        .and_then(|decision| decision.value.as_f64())
        .unwrap_or(
            hotend_settings::RuleBook::builtin()
                .unwrap()
                .data()
                .baseline
                .first_layer_height_mm,
        );
    let layers = text("plate:1:layers");
    assert!(
        layers.starts_with(&format!(
            "{header_layers} layers in the sliced file. As planned, the first layer is "
        )),
        "{layers}"
    );
    assert!(
        layers.contains(&format!("first layer is {} mm", two(first))),
        "{layers}"
    );
    assert!(layers.ends_with("and the others 0.2 mm."), "{layers}");
    assert!(text("plate:1:adhesion").starts_with("As planned: "));
    assert!(text("plate:1:proof").starts_with("The proof passed"));
    // No slicer key of the keymap and no preset name in what people read.
    let keymap = hotend_slicer::keymap::Keymap::builtin().unwrap();
    for row in &rows {
        assert!(!row.text.contains('@'), "{row:?}");
        for key in keymap.keys() {
            assert!(!row.text.contains(key), "{key} in {row:?}");
        }
    }
    assert!(core.simulated_printer_wire_log().is_empty());
}

/// A region test piece with the real program, through the core as the app does it: the
/// synthetic case of the engine's tests (a floor with an opening whose width is a guess) is
/// built with one region round the opening, sliced whole, then its test piece alone. The
/// piece's file passes the same proof as any file, its record names the piece, a proposal
/// with the piece takes the piece's file and one without takes the whole part's, and the
/// review says it is a test piece. Nothing is confirmed or sent: both jobs are cancelled and
/// the simulated printer's log stays empty. It prints the whole part's sliced time, the
/// piece's, and the piece's share of the volume.
#[tokio::test]
#[ignore = "needs an installed Bambu Studio and Hotend's Python environment; run with `-- --ignored`"]
async fn a_test_piece_is_sliced_by_the_real_bambu_studio_and_reviewed_apart_from_the_whole_part() {
    use hotend_core::{
        Core, CoreConfig, DeliveryChoice, MemorySecretStore, PreviewsMode, SecretBackend, Settings,
    };
    let test =
        "a_test_piece_is_sliced_by_the_real_bambu_studio_and_reviewed_apart_from_the_whole_part";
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
        plate_type: Some("textured-pei".into()),
        // Bambu Connect takes only a file with plate previews.
        previews: PreviewsMode::HotendMade,
        ..Settings::default()
    };
    settings
        .slicer_executables
        .insert("bambu-studio".into(), installation.path.clone());
    settings.material.id = "pla-generic".into();
    settings.material.family = "PLA".into();
    core.settings_set(settings).await.unwrap();
    let model = include_str!("../../../python/tests/models/region_case.py").replace(
        "# TEST_PIECES",
        r#"TEST_PIECES = {"camera": {"part": "case", "box": {"center": [0, 0, 1],
    "size": [70, 30, 4]}, "tests": ["cam_w"], "label": "Camera opening"}}"#,
    );
    let project = core.project_create("Region case").await.unwrap().id;
    let built = core
        .model_build(&project, None, &model, Default::default(), "")
        .await
        .unwrap();
    assert!(built.version.is_some(), "{:?}", built.result.error);

    // The whole part, then its test piece, each sliced by the real program and proven.
    let proven = |slice: &hotend_core::SliceOutcome| {
        slice
            .summary
            .warnings
            .iter()
            .any(|warning| warning.code == "print_settings_proven")
    };
    let whole = core
        .slice_run(&project, None, "demo-0.20mm", None, None)
        .await
        .unwrap_or_else(|error| panic!("the whole part was not sliced: {error}"));
    assert!(proven(&whole), "{:?}", whole.summary.warnings);
    let offer = whole
        .test_piece_offer
        .clone()
        .expect("the camera piece is offered");
    assert_eq!(offer.piece.name, "camera");
    let piece = core
        .slice_run(&project, None, "demo-0.20mm", None, Some("camera"))
        .await
        .unwrap_or_else(|error| panic!("the test piece was not sliced: {error}"));
    assert!(proven(&piece), "{:?}", piece.summary.warnings);
    assert_eq!(
        piece.record.job["test_piece"],
        serde_json::json!({"name": "camera", "label": "Camera opening", "part": "case"})
    );
    assert_ne!(piece.summary.sha256, whole.summary.sha256);
    // The file is the real program's: its own layer count, a plate of its own.
    let gcode = plate_gcode(&piece.output_path);
    let header_layers: u32 = gcode
        .lines()
        .find_map(|line| line.strip_prefix("; total layer number: "))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(header_layers, piece.summary.layers);

    // Proposals by kind: with the piece its file, without it the whole part's.
    let piece_job = core
        .print_propose(&project, None, "", Some("camera"))
        .await
        .unwrap();
    assert_eq!(piece_job.slice_sha256, piece.summary.sha256);
    let review = core
        .print_review(&piece_job.id, DeliveryChoice::BambuConnect)
        .await
        .unwrap_or_else(|error| panic!("the check refused the piece's file: {error}"));
    let facts = review
        .test_piece
        .clone()
        .expect("the review names a test piece");
    assert_eq!(facts.piece.name, "camera");
    assert_eq!(facts.piece.label, "Camera opening");
    assert_eq!(review.pieces, ["case_camera"]);
    core.print_cancel(&piece_job.id).await.unwrap();
    let whole_job = core.print_propose(&project, None, "", None).await.unwrap();
    assert_eq!(whole_job.slice_sha256, whole.summary.sha256);
    let review = core
        .print_review(&whole_job.id, DeliveryChoice::BambuConnect)
        .await
        .unwrap_or_else(|error| panic!("the check refused the whole part's file: {error}"));
    assert_eq!(review.test_piece, None);
    assert_eq!(review.pieces, ["case"]);
    core.print_cancel(&whole_job.id).await.unwrap();
    assert!(core.simulated_printer_wire_log().is_empty());

    println!(
        "whole part sliced: {:.0} s; test piece sliced: {:.0} s ({:.3} of the whole part's \
         time); piece volume share: {:.4}; filament {:.2} g and {:.2} g; nothing sent",
        whole.summary.time_s,
        piece.summary.time_s,
        piece.summary.time_s / whole.summary.time_s,
        offer.share,
        whole
            .summary
            .filament
            .iter()
            .map(|use_| use_.grams)
            .sum::<f64>(),
        piece
            .summary
            .filament
            .iter()
            .map(|use_| use_.grams)
            .sum::<f64>(),
    );
}

/// A short step supporting a ledge 0.6 mm above the bed. A tree has no room
/// for a trunk there, so its interface can itself touch the bed.
#[test]
#[ignore = "needs an installed Bambu Studio; run with --ignored"]
fn a_support_interface_on_the_bed_runs_at_the_first_layer_wall_speed() {
    let slicer = slicer();
    let Some(installation) = real_bambu_studio("support interface on bed", &slicer) else {
        return;
    };
    for (foot, speed) in [(10., 20.), (2., 15.)] {
        let dir = JobDir::new(&[]);
        let profile = [
            (0., 0.),
            (foot, 0.),
            (foot, 0.6),
            (40., 0.6),
            (40., 9.),
            (0., 9.),
        ];
        let mut faces = vec![[0, 1, 2], [0, 2, 5], [2, 3, 4], [2, 4, 5]];
        for [a, b, c] in faces.clone() {
            faces.push([c + 6, b + 6, a + 6]);
        }
        for i in 0..6 {
            let j = (i + 1) % 6;
            faces.extend([[i, i + 6, j], [j, i + 6, j + 6]]);
        }
        let mut stl = std::fs::File::create(dir.path.join("input/ledge.stl")).unwrap();
        writeln!(stl, "solid ledge").unwrap();
        for triangle in faces {
            writeln!(stl, "  facet normal 0 0 0\n    outer loop").unwrap();
            for i in triangle {
                let (x, z) = profile[i % 6];
                let y = 20 * (i / 6);
                writeln!(stl, "      vertex {x} {y} {z}").unwrap();
            }
            writeln!(stl, "    endloop\n  endfacet").unwrap();
        }
        writeln!(stl, "endsolid ledge").unwrap();
        drop(stl);
        let mut piece = piece_facts(foot * 20., 2. * (20. + foot), 20., 9.);
        piece.slenderness = piece.height_mm / foot;
        piece.overhang_mm2 = (40. - foot) * 20.;
        piece.overhang_regions = None;
        let mut job = x2d_job(
            &dir,
            "ledge.stl",
            vec![filament(1, "pla-generic", "PLA", 1)],
        );
        job.bed_type = Some("textured-pei".into());
        job.extents.clear();
        job.print_settings = Some(plan_for(piece).settings.unwrap());
        let result = slicer.slice_with(&installation, &job).unwrap();
        assert!(codes(&result.warnings).contains(&"print_settings_proven"));
        let gcode = plate_gcode(&dir.path.join(result.output));
        for feature in ["Support interface", "Outer wall"] {
            let rates = first_layer_feeds(&gcode, feature);
            assert!(!rates.is_empty(), "{feature} missing from first layer");
            assert!(
                rates.iter().all(|v| (*v - speed).abs() < 1e-6),
                "{feature}: {rates:?}"
            );
        }
    }
}
