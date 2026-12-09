//! The folder layout of a Hotend that Setup installed.

use std::path::Path;

/// Whether `program` lies where Setup puts Hotend's programs: Setup writes its version file
/// beside the `bin` folder of the Hotend it installs, and a build from a checkout has none.
/// It decides only which advice Hotend gives (run Setup again, or do it yourself).
pub fn in_setup_layout(program: &Path) -> bool {
    program.parent().is_some_and(|bin| {
        bin.file_name().is_some_and(|name| name == "bin")
            && bin.with_file_name("hotend-payload.json").is_file()
    })
}
