//! Read-only scanner probe for benchmarks/manufacturing/external/compat.py.
//! No printer or slicing API is involved. Scanner output is not a print verdict.
use hotend_slicer::{
    output::gcode::ScanLimits,
    proof::{self, GcodeFacts},
};
use serde_json::json;
use std::{error::Error, io};

fn main() -> Result<(), Box<dyn Error>> {
    let limits = ScanLimits {
        header_bytes: 1 << 20,
        scan_bytes: 1 << 30,
        line_bytes: 16384,
    };
    let result = proof::scan(io::stdin().lock(), GcodeFacts::builtin()?, &limits);
    println!(
        "{}",
        json!({
            "incomplete":result.incomplete, "layers":result.layers_seen,
            "part_moves":result.part.moves,"start_ended":result.part.start_ended,
            "support_moves":result.support_moves, "spatial":result.spatial,
        })
    );
    Ok(())
}
