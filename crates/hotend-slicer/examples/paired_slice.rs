//! Offline benchmark driver. See benchmarks/manufacturing/external.
//! The stock arm uses the installed system profiles without Hotend's plan.
use hotend_core::{modeling::PlanBasis, settings::Settings, slicing::support};
use hotend_slicer::{
    Extent, FilamentAssignment, SliceJob, Slicer, SlicerConfig,
    output::gcode::ScanLimits,
    proof::{self, GcodeFacts},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{env, error::Error, fs, path::PathBuf};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Arm {
    Stock,
    Centered,
    Pose,
    Planned,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    arm: Arm,
    min: [f64; 3],
    max: [f64; 3],
    facts: Option<Value>,
}

fn run() -> Result<Value, Box<dyn Error>> {
    let dir = env::current_dir()?;
    let input: Request = serde_json::from_reader(fs::File::open("request.json")?)?;
    let stock = matches!(input.arm, Arm::Stock);
    let planned = matches!(input.arm, Arm::Planned);
    let settings = Settings {
        printer_id: "bambu-x2d".into(),
        plate_type: Some("textured-pei".into()),
        nozzle_diameter_mm: Some(0.4),
        ..Default::default()
    };
    if settings.material.id != "pla-generic" {
        return Err("expected Generic PLA".into());
    }
    let mut plan = Value::Null;
    let print_settings = if planned {
        let basis = PlanBasis::new(&settings, input.facts.ok_or("missing plate facts")?, 1);
        let computed = basis.plan()?;
        let Some(preset) = computed.plan.settings else {
            return Ok(json!({"status":"blocked","reason":computed.plan.blocked}));
        };
        let room = basis.room_mm()?.ok_or("missing placement clearance")?;
        plan = json!({"settings":preset,"sha256":computed.sha256,"warnings":computed.plan.warnings,
                    "brim_room_mm":room.brim_mm,"support_room_mm":room.supports_mm});
        let pad = room.brim_mm + room.supports_mm;
        if (0..2).any(|i| input.min[i] < 5. + pad || input.max[i] > 251. - pad)
            || (input.min[1] <= 8. + pad && input.min[0] <= 145. + pad && input.max[0] >= 55. - pad)
        {
            return Ok(json!({"status":"blocked","reason":"centered_clearance","plan":plan}));
        }
        Some(preset)
    } else {
        None
    };
    let job = SliceJob {
        job_dir: dir,
        inputs: vec![PathBuf::from(if stock { "model.stl" } else { "plate.3mf" })],
        printer: settings.printer_id,
        process_profile: "standard-0.20mm".into(),
        filaments: vec![FilamentAssignment {
            slot: 1,
            filament_profile: settings.material.id,
            family: settings.material.family,
            nozzle_id: 1,
        }],
        plate: 1,
        arrange: stock,
        extents: if stock {
            vec![]
        } else {
            vec![Extent {
                name: "model".into(),
                slot: 1,
                min: input.min,
                max: input.max,
                placed: true,
            }]
        },
        bed_type: settings.plate_type,
        print_settings,
        nozzle_diameter_mm: Some(0.4),
        plate_previews: None,
    };
    let mut config = SlicerConfig::new()?;
    config.profile_reader = Some(
        env::current_exe()?
            .parent()
            .and_then(|p| p.parent())
            .ok_or("expected target profile/examples")?
            .join("hotend-profile-flatten"),
    );
    let slicer = Slicer::new(config)?;
    let sliced = match slicer.slice(&job) {
        Ok(r) => r,
        Err(e) => {
            return Ok(
                json!({"status":"refused","code":e.code(),"detail":e.to_string(),"plan":plan}),
            );
        }
    };
    let expected = if planned {
        "print_settings_proven"
    } else {
        "print_settings_missing"
    };
    if !sliced.warnings.iter().any(|w| w.code == expected)
        || sliced.slicer.version != "02.09.01.70"
        || sliced.layers.unwrap_or_default() == 0
        || sliced.time_s.unwrap_or_default() <= 0.0
    {
        return Err("unverified slicer version, preset or empty output".into());
    }
    // Re-scan both arms identically. This is a measurement, never permission to print.
    let mut archive = zip::ZipArchive::new(fs::File::open(job.job_dir.join(&sliced.output))?)?;
    let entry = archive.by_name("Metadata/plate_1.gcode")?;
    let limits = ScanLimits {
        header_bytes: 1 << 20,
        scan_bytes: 1 << 30,
        line_bytes: 16384,
    };
    let scan = proof::scan(entry, GcodeFacts::builtin()?, &limits);
    if scan.incomplete || Some(scan.layers_seen) != sliced.layers {
        return Err("incomplete toolpath scan or layer count mismatch".into());
    }
    Ok(json!({"status":"sliced","slice":sliced,"plan":plan,
        "support_moves":scan.support_moves,"spatial":scan.spatial}))
}

/// Ask the product for the single trial direction, then apply its selection rule.
fn compare(choose: bool) -> Result<Value, Box<dyn Error>> {
    let read = |dir: &str| -> Result<_, Box<dyn Error>> {
        let value: Value =
            serde_json::from_reader(fs::File::open(format!("{dir}/measured.json"))?)?;
        if value["status"] != "sliced" {
            return Ok(None);
        }
        let slice =
            hotend_slicer::backend::to_summary(serde_json::from_value(value["slice"].clone())?)?;
        Ok(Some(slice))
    };
    let Some(first) = read("planned")? else {
        return Ok(Value::Null);
    };
    let pose: Value = serde_json::from_reader(fs::File::open("orientation.json")?)?;
    let up = serde_json::from_value(pose["up"].clone())?;
    // Historical runs recorded only the proposed direction and source pose.
    let list: &[Value] = match pose.get("candidates") {
        None => &[],
        Some(list) => list.as_array().ok_or("invalid candidates")?,
    };
    let source_ok = pose["as_received"]["contact"]
        .as_f64()
        .is_some_and(|v| v >= 1.);
    let Some(trial) = support::trial(up, list, source_ok, &first) else {
        return Ok(Value::Null);
    };
    let source = support::same_up(trial, support::SOURCE);
    let up = if source { support::SOURCE } else { trial };
    if !choose {
        return Ok(json!(up));
    }
    let name = if source { "original" } else { "candidate" };
    let reason = read(name)?.and_then(|second| support::reason(&first, &second, source));
    Ok(
        json!({"trial":name,"up":up,"chosen":if reason.is_some(){name}else{"planned"},"reason":reason}),
    )
}

fn main() -> Result<(), Box<dyn Error>> {
    let result = match env::args().nth(1).as_deref() {
        Some("--trial") => compare(false)?,
        Some("--choose") => compare(true)?,
        None => run()?,
        _ => return Err("unknown comparison mode".into()),
    };
    println!("{result}");
    Ok(())
}
