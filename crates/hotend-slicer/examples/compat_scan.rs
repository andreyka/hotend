//! Read-only probe for the external toolpath evaluation. No printer, job or settings proof.
use hotend_slicer::{
    analysis,
    output::gcode::ScanLimits,
    proof::{self, GcodeFacts},
};
use std::{env, error::Error, io};

fn main() -> Result<(), Box<dyn Error>> {
    let limits = ScanLimits {
        header_bytes: 1 << 20,
        scan_bytes: 1 << 30,
        line_bytes: 16384,
    };
    if env::args().nth(1).as_deref() == Some("--proof") {
        // Preserve the original Bambu-only reader for the separate comment experiment.
        let scan = proof::scan(io::stdin().lock(), GcodeFacts::builtin()?, &limits);
        println!(
            "{}",
            serde_json::json!({
                "incomplete":scan.incomplete,"layers":scan.layers_seen,
                "part_moves":scan.part.moves,"start_ended":scan.part.start_ended,
                "support_moves":scan.support_moves,"spatial":scan.spatial,
            })
        );
    } else {
        let result = analysis::inspect(io::stdin().lock(), &limits)?;
        println!("{}", serde_json::to_string(&result)?);
    }
    Ok(())
}
