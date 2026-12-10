//! The helper with Cisco's real library, inside the sandbox's `decoder` profile.
//!
//! Ignored by default: run with `--ignored` and `HOTEND_TEST_OPENH264` set to Cisco's
//! `libopenh264-2.7.0-linux64.8.so` on this computer, and `HOTEND_SANDBOX_BIN` to the
//! sandbox launcher. The test makes its own picture: it encodes a colour pattern with the
//! same library outside the sandbox, then has the helper decode it inside. Before the library
//! is loaded outside the sandbox, its SHA-256 must be the one the helper pins.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use hotend_sandbox::{Policy, Profile};
use openh264::OpenH264API;
use openh264::encoder::{Encoder, EncoderConfig};
use openh264::formats::{RgbSliceU8, YUVBuffer};
use sha2::{Digest, Sha256};

const HELPER: &str = env!("CARGO_BIN_EXE_hotend-decode");
const WIDTH: usize = 64;
const HEIGHT: usize = 48;

fn library() -> PathBuf {
    let path = std::env::var_os("HOTEND_TEST_OPENH264")
        .map(PathBuf::from)
        .expect("HOTEND_TEST_OPENH264 names Cisco's library");
    assert!(path.is_file(), "HOTEND_TEST_OPENH264 is not a file");
    assert!(
        std::env::var_os(hotend_sandbox::LAUNCHER_ENV).is_some(),
        "{} names the sandbox launcher",
        hotend_sandbox::LAUNCHER_ENV
    );
    path.canonicalize().unwrap()
}

/// Four blocks of colour, so a swapped or shifted plane shows.
fn pattern() -> Vec<u8> {
    let mut rgb = Vec::with_capacity(WIDTH * HEIGHT * 3);
    for row in 0..HEIGHT {
        for col in 0..WIDTH {
            let pixel = match (row < HEIGHT / 2, col < WIDTH / 2) {
                (true, true) => [200, 40, 40],
                (true, false) => [40, 200, 40],
                (false, true) => [40, 40, 200],
                (false, false) => [220, 220, 220],
            };
            rgb.extend_from_slice(&pixel);
        }
    }
    rgb
}

/// The SHA-256 the helper pins (`OPENH264_SHA256` in src/main.rs).
fn pinned() -> &'static str {
    let source = include_str!("../src/main.rs");
    let after = source
        .split_once("pub const OPENH264_SHA256: &str =")
        .expect("the helper pins a hash")
        .1;
    after
        .split('"')
        .nth(1)
        .expect("the pinned hash is a string")
}

/// The pattern as Annex B bytes: the parameter sets and one key picture. The library is
/// loaded here, outside the sandbox, only when it is the pinned file.
fn encoded(library: &Path, rgb: &[u8]) -> Vec<u8> {
    let bytes = std::fs::read(library).unwrap();
    let sha256: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        sha256,
        pinned(),
        "HOTEND_TEST_OPENH264 is not Cisco's pinned file"
    );
    let api = OpenH264API::from_blob_path(library).unwrap();
    let mut encoder = Encoder::with_api_config(api, EncoderConfig::new()).unwrap();
    let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(rgb, (WIDTH, HEIGHT)));
    encoder.encode(&yuv).unwrap().to_vec()
}

/// Runs the helper in the `decoder` profile on `input`; its exit code and picture, if any.
fn decode_in_sandbox(library: &Path, input: &[u8]) -> (i32, Option<Vec<u8>>) {
    decode_as(library, input, None, "frame.png")
}

/// [`decode_in_sandbox`] with the helper's last argument, when given, and the file it writes.
fn decode_as(
    library: &Path,
    input: &[u8],
    form: Option<&str>,
    written: &str,
) -> (i32, Option<Vec<u8>>) {
    let tmp = tempfile::tempdir().unwrap();
    let job = tmp.path().canonicalize().unwrap().join("job");
    std::fs::create_dir(&job).unwrap();
    std::fs::write(job.join("input.h264"), input).unwrap();
    let helper = Path::new(HELPER).canonicalize().unwrap();
    let policy = Policy::new(Profile::Decoder, &job)
        .read_only(library)
        .read_only(&helper);
    let arguments = [library.as_os_str(), job.as_os_str()]
        .into_iter()
        .chain(form.map(std::ffi::OsStr::new));
    let status = hotend_sandbox::command(&policy, &helper, arguments)
        .unwrap()
        .status()
        .unwrap();
    let code = status.code().expect("the launcher ends with an exit code");
    (code, std::fs::read(job.join(written)).ok())
}

#[test]
#[ignore = "needs Cisco's library on this computer (HOTEND_TEST_OPENH264)"]
fn the_helper_decodes_one_key_picture_inside_the_decoder_profile() {
    let library = library();
    let rgb = pattern();
    let (code, frame) = decode_in_sandbox(&library, &encoded(&library, &rgb));
    assert_eq!(code, 0, "the helper decoded the picture");
    let frame = frame.expect("frame.png written");
    let decoder = png::Decoder::new(std::io::Cursor::new(frame));
    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!((info.width as usize, info.height as usize), (WIDTH, HEIGHT));
    assert_eq!(info.color_type, png::ColorType::Rgb);
    let pixels = &pixels[..info.buffer_size()];
    // Each block's centre is close to its colour: lossy coding moves values a little.
    for (row, col) in [(12, 16), (12, 48), (36, 16), (36, 48)] {
        let at = (row * WIDTH + col) * 3;
        for channel in 0..3 {
            let got = i32::from(pixels[at + channel]);
            let want = i32::from(rgb[at + channel]);
            assert!(
                (got - want).abs() <= 24,
                "pixel ({row}, {col}) channel {channel}: {got}, expected about {want}"
            );
        }
    }
}

#[test]
#[ignore = "needs Cisco's library on this computer (HOTEND_TEST_OPENH264)"]
fn the_small_form_is_the_size_and_the_plain_pixels_inside_the_decoder_profile() {
    let library = library();
    let rgb = pattern();
    let input = encoded(&library, &rgb);
    let (code, frame) = decode_as(&library, &input, Some("small"), "frame.rgb");
    assert_eq!(code, 0, "the helper decoded the picture");
    let frame = frame.expect("frame.rgb written");
    assert_eq!(frame[..4], (WIDTH as u32).to_le_bytes());
    assert_eq!(frame[4..8], (HEIGHT as u32).to_le_bytes());
    assert_eq!(frame.len(), 8 + WIDTH * HEIGHT * 3);
    let at = (36 * WIDTH + 16) * 3;
    for channel in 0..3 {
        let got = i32::from(frame[8 + at + channel]);
        assert!((got - i32::from(rgb[at + channel])).abs() <= 24, "{got}");
    }
    let (code, frame) = decode_as(&library, &input, Some("large"), "frame.rgb");
    assert_eq!((code, frame), (2, None), "no other form is known");
}

#[test]
#[ignore = "needs Cisco's library on this computer (HOTEND_TEST_OPENH264)"]
fn bytes_that_are_no_picture_give_no_picture_inside_the_decoder_profile() {
    let library = library();
    let (code, frame) = decode_in_sandbox(&library, &[0x5a; 512]);
    assert!(
        code == 10 || code == 11,
        "no picture or a refusal, not {code}"
    );
    assert!(frame.is_none());
}
