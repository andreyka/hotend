//! The helper's refusals, run without Cisco's library: none of these tests loads a codec.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::Command;

const HELPER: &str = env!("CARGO_BIN_EXE_hotend-decode");

struct Job {
    _tmp: tempfile::TempDir,
    library: PathBuf,
    job: PathBuf,
}

/// A job folder holding `input.h264`, beside a file that is not the pinned library.
fn job() -> Job {
    let tmp = tempfile::tempdir().unwrap();
    let library = tmp.path().join("libopenh264-2.7.0-linux64.8.so");
    std::fs::write(&library, b"not Cisco's library").unwrap();
    let job = tmp.path().join("job");
    std::fs::create_dir(&job).unwrap();
    std::fs::write(job.join("input.h264"), b"\0\0\0\x01\x67\x42").unwrap();
    Job {
        _tmp: tmp,
        library,
        job,
    }
}

fn run(args: &[&Path]) -> i32 {
    Command::new(HELPER)
        .args(args)
        .status()
        .unwrap()
        .code()
        .expect("the helper ends with an exit code")
}

#[test]
fn called_with_other_than_two_arguments_it_is_a_usage_error() {
    let job = job();
    assert_eq!(run(&[]), 2);
    assert_eq!(run(&[&job.library]), 2);
    assert_eq!(run(&[&job.library, &job.job, &job.job]), 2);
}

#[test]
fn a_job_without_its_input_is_a_usage_error() {
    let job = job();
    std::fs::remove_file(job.job.join("input.h264")).unwrap();
    assert_eq!(run(&[&job.library, &job.job]), 2);
}

#[test]
fn an_input_reached_through_a_link_is_not_read() {
    let job = job();
    let real = job.job.join("elsewhere.h264");
    std::fs::rename(job.job.join("input.h264"), &real).unwrap();
    std::os::unix::fs::symlink(&real, job.job.join("input.h264")).unwrap();
    assert_eq!(run(&[&job.library, &job.job]), 2);
}

#[test]
fn a_library_whose_hash_is_not_the_pinned_one_is_refused_before_loading() {
    let job = job();
    assert_eq!(run(&[&job.library, &job.job]), 12);
    assert!(!job.job.join("frame.png").exists());
}

#[test]
fn the_stream_mode_refuses_the_same_libraries_before_it_reads_or_says_anything() {
    let job = job();
    for there in [true, false] {
        if !there {
            std::fs::remove_file(&job.library).unwrap();
        }
        let output = Command::new(HELPER)
            .arg("--stream")
            .arg(&job.library)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(12));
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn a_missing_library_is_refused() {
    let job = job();
    std::fs::remove_file(&job.library).unwrap();
    assert_eq!(run(&[&job.library, &job.job]), 12);
}

#[test]
fn a_picture_already_in_the_job_folder_is_not_overwritten() {
    let job = job();
    std::fs::write(job.job.join("frame.png"), b"kept").unwrap();
    assert_eq!(run(&[&job.library, &job.job]), 2);
    assert_eq!(std::fs::read(job.job.join("frame.png")).unwrap(), b"kept");
}

/// The core reads the helper's exit codes and pins the library's hash; both sides must say
/// the same.
#[test]
fn the_exit_codes_and_the_pinned_hash_are_the_cores() {
    let camera = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../hotend-core/src/camera.rs"),
    )
    .unwrap();
    let helper =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs")).unwrap();
    for line in [
        "pub const DECODED: i32 = 0;",
        "pub const NO_PICTURE: i32 = 10;",
        "pub const DECODER_REFUSED: i32 = 11;",
        "pub const LIBRARY_REFUSED: i32 = 12;",
        "pub const TOO_LARGE: i32 = 13;",
        "pub const USAGE: i32 = 2;",
        "\"1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3\";",
    ] {
        assert!(camera.contains(line), "the core lacks {line}");
        assert!(helper.contains(line), "the helper lacks {line}");
    }
}

/// The same for what the two say to each other in the stream mode.
#[test]
fn the_stream_modes_flags_and_status_bytes_are_the_cores() {
    let at = Path::new(env!("CARGO_MANIFEST_DIR"));
    let core = std::fs::read_to_string(at.join("../hotend-core/src/camera_video.rs")).unwrap();
    let helper = std::fs::read_to_string(at.join("src/stream.rs")).unwrap();
    for line in [
        "const KEY: u8 = 1;",
        "const WANTED: u8 = 2;",
        "pub const READY: u8 = 1;",
        "pub const PICTURE: u8 = 2;",
        "pub const DECODED: u8 = 3;",
        "pub const NOTHING: u8 = 4;",
        "pub const REFUSED: u8 = 5;",
    ] {
        assert!(core.contains(line), "the core lacks {line}");
        assert!(helper.contains(line), "the helper lacks {line}");
    }
}
