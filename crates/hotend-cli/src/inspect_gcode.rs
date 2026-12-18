//! Read-only local file inspection. Never creates a project, trusts a printer
//! profile or routes external G-code to a delivery backend.
use crate::error::CliError;
use hotend_slicer::{analysis, output::gcode::ScanLimits};
use std::{fs, io::BufReader, path::Path};

pub(crate) fn run(path: &Path, json: bool) -> Result<(), CliError> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(CliError::failed(
            "Choose a regular, uncompressed G-code file.",
        ));
    }
    let file = fs::File::open(path)?;
    let limits = ScanLimits {
        header_bytes: 1 << 20,
        scan_bytes: 1 << 30,
        line_bytes: 16384,
    };
    if !file.metadata()?.is_file() || file.metadata()?.len() > limits.scan_bytes {
        return Err(CliError::failed(
            "Choose a regular G-code file up to 1 GiB.",
        ));
    }
    let scan = analysis::inspect(BufReader::new(file), &limits)
        .map_err(|err| CliError::failed(err.to_string()))?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&scan).map_err(|e| CliError::failed(e.to_string()))?
        );
    } else {
        println!(
            "{:?}    {} layers    {} extrusion moves    {} support moves",
            scan.dialect, scan.layers, scan.part_moves, scan.support_moves
        );
        if let Some(bounds) = scan.centerline_bounds_mm {
            let [[x0, x1], [y0, y1], [z0, z1]] = bounds;
            println!(
                "Model path centers (mm)    X {x0:.2} – {x1:.2}    Y {y0:.2} – {y1:.2}    Z {z0:.2} – {z1:.2}"
            );
        }
        if let Some(spatial) = scan.spatial {
            if let Some([x, y, z]) = spatial.model_size_mm {
                println!("Estimated model envelope    {x:.2} × {y:.2} × {z:.2} mm");
            }
            if let Some(area) = spatial.first_layer_contact_mm2 {
                println!("Estimated first-layer model contact    {area:.1} mm²");
            }
            if let Some(count) = spatial.unsupported_islands {
                println!("Potentially unsupported wall islands    {count}");
            }
        }
        for note in scan.notes {
            println!("{note}");
        }
        println!("Advisory only. Printer compatibility and print settings have not been verified.");
    }
    if scan.incomplete
        || !scan.start_ended
        || scan.layers == 0
        || scan.part_moves == 0
        || scan.centerline_bounds_mm.is_none()
    {
        return Err(CliError::failed(
            "No measurable model paths in a complete, recognized print section. Check the slicer and file format.",
        ));
    }
    Ok(())
}
