//! The helper with Cisco's real library, inside the sandbox's `decoder` profile.
//!
//! Ignored by default: run with `--ignored` and `HOTEND_TEST_OPENH264` set to Cisco's
//! `libopenh264-2.7.0-linux64.8.so` on this computer, and `HOTEND_SANDBOX_BIN` to the
//! sandbox launcher. The test makes its own picture: it encodes a colour pattern with the
//! same library outside the sandbox, then has the helper decode it inside. Before the library
//! is loaded outside the sandbox, its SHA-256 must be the one the helper pins.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "../../hotend-printer/tests/support/h264.rs"]
mod h264;

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use h264::{Moving, Size, annex_b, high_sps, pps};
use hotend_sandbox::{Policy, Profile};
use openh264::OpenH264API;
use openh264::decoder::{Decoder, DecoderConfig, Flush};
use openh264::encoder::{Encoder, EncoderConfig, IntraFramePeriod, Profile as Coding};
use openh264::formats::{RgbSliceU8, YUVBuffer, YUVSource};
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

/// Loading the library outside the sandbox is fine only when it is the pinned file.
fn checked(library: &Path) {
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
}

/// The pattern as Annex B bytes: the parameter sets and one key picture. The library is
/// loaded here, outside the sandbox, only when it is the pinned file.
fn encoded(library: &Path, rgb: &[u8]) -> Vec<u8> {
    checked(library);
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

/// A moving picture of `width` x `height`: shifting bands with a bright block that travels.
fn moving(width: usize, height: usize, at: usize) -> Vec<u8> {
    let block = (at * 7 % (width - 32), at * 3 % (height - 32));
    let mut rgb = Vec::with_capacity(width * height * 3);
    for row in 0..height {
        for col in 0..width {
            let inside =
                (block.0..block.0 + 32).contains(&col) && (block.1..block.1 + 32).contains(&row);
            rgb.extend_from_slice(&if inside {
                [240, 240, 240]
            } else {
                [
                    ((col + at * 2) % 200) as u8,
                    ((row + at) % 200) as u8,
                    ((col + row) % 180) as u8,
                ]
            });
        }
    }
    rgb
}

/// `count` pictures of a moving High-profile stream, each as one Annex B piece: a key picture
/// with its parameter sets every `key_every`, dependent ones between, several slices each.
fn stream(library: &Path, size: (usize, usize), count: usize, key_every: u32) -> Vec<Vec<u8>> {
    checked(library);
    let api = OpenH264API::from_blob_path(library).unwrap();
    let config = EncoderConfig::new()
        .profile(Coding::High)
        .skip_frames(false)
        .max_slice_len(1200)
        .intra_frame_period(IntraFramePeriod::from_num_frames(key_every));
    let mut encoder = Encoder::with_api_config(api, config).unwrap();
    (0..count)
        .map(|at| {
            let rgb = moving(size.0, size.1, at);
            let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(&rgb, size));
            encoder.encode(&yuv).unwrap().to_vec()
        })
        .collect()
}

/// What a decoder gave back for the pictures of a [`Moving`] stream.
#[derive(Debug, Default, PartialEq, Eq)]
struct Given {
    /// Pictures that are exactly what was coded, in order.
    right: usize,
    wrong: usize,
    /// Calls that gave no picture and no error.
    none: usize,
    refused: usize,
}

/// Decodes `count` pictures of a hand-made High-profile stream in order with one decoder.
fn moving_decoded(library: &Path, count: usize, flush: Flush) -> Given {
    checked(library);
    let api = OpenH264API::from_blob_path(library).unwrap();
    let config = DecoderConfig::new().flush_after_decode(flush);
    let mut decoder = Decoder::with_api_config(api, config).unwrap();
    let size = Size {
        width_mbs: 8,
        height_mbs: 6,
    };
    let mut stream = Moving::new(size, 30, 3);
    let mut coded = std::collections::VecDeque::new();
    let mut given = Given::default();
    for _ in 0..count {
        let (units, key) = stream.next_picture();
        let picture = if key {
            annex_b([&high_sps(size), &pps()].into_iter().chain(&units))
        } else {
            annex_b(&units)
        };
        coded.push_back(stream.luma.clone());
        match decoder.decode(&picture) {
            Ok(Some(yuv)) => {
                let (stride, _, _) = yuv.strides();
                let luma: Vec<u8> = (0..coded[0].len())
                    .map(|mb| {
                        let (col, row) = (mb % 8 * 16 + 7, mb / 8 * 16 + 7);
                        yuv.y()[row * stride + col]
                    })
                    .collect();
                // A picture that a refused one hides is not waited for.
                if let Some(at) = coded.iter().position(|coded| *coded == luma) {
                    coded.drain(..=at);
                    given.right += 1;
                } else {
                    given.wrong += 1;
                }
            }
            Ok(None) => given.none += 1,
            Err(_) => given.refused += 1,
        }
    }
    given
}

/// Why the helper's stream mode switches the decoder's flush off. With the flush after each
/// picture, the decoder runs out of picture memory a few pictures after each key picture and
/// refuses the rest up to the next one. The stream has to say its pictures' order in each
/// picture, as a camera's does: the library's own encoder does not.
#[test]
#[ignore = "needs Cisco's library on this computer (HOTEND_TEST_OPENH264)"]
fn pictures_between_key_pictures_decode_only_without_the_flush() {
    let library = library();
    let without = moving_decoded(&library, 330, Flush::NoFlush);
    let with = moving_decoded(&library, 330, Flush::Flush);
    println!("without the flush {without:?}, with it {with:?}");
    assert_eq!((without.wrong, without.refused), (0, 0));
    assert!(without.right >= 329, "at most one is still held");
    assert!(with.refused > 200);
}

/// The helper's stream mode in the `decoder` profile, with no writable folder.
struct Streaming {
    _tmp: tempfile::TempDir,
    child: std::process::Child,
    input: Option<std::process::ChildStdin>,
    output: std::process::ChildStdout,
}

impl Streaming {
    fn start(library: &Path) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let job = tmp.path().canonicalize().unwrap().join("job");
        std::fs::create_dir(&job).unwrap();
        let helper = std::env::var_os("HOTEND_TEST_DECODE")
            .map_or_else(|| PathBuf::from(HELPER), PathBuf::from)
            .canonicalize()
            .unwrap();
        let policy = Policy::new(Profile::Decoder, &job)
            .job_read_only()
            .read_only(library)
            .read_only(&helper);
        let arguments = [std::ffi::OsStr::new("--stream"), library.as_os_str()];
        let mut child = hotend_sandbox::command(&policy, &helper, arguments)
            .unwrap()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = child.stdout.take().unwrap();
        let mut ready = [0];
        output.read_exact(&mut ready).unwrap();
        assert_eq!(ready, [1], "the library is loaded");
        Self {
            _tmp: tmp,
            input: child.stdin.take(),
            output,
            child,
        }
    }

    /// The status byte for one picture, and the picture that followed it.
    fn feed(&mut self, picture: &[u8], flags: u8) -> (u8, Option<(u32, u32, Vec<u8>)>) {
        let input = self.input.as_mut().unwrap();
        input
            .write_all(&(picture.len() as u32).to_le_bytes())
            .unwrap();
        input.write_all(&[flags]).unwrap();
        input.write_all(picture).unwrap();
        let mut status = [0];
        self.output.read_exact(&mut status).unwrap();
        if status != [2] {
            return (status[0], None);
        }
        let mut sides = [0; 8];
        self.output.read_exact(&mut sides).unwrap();
        let width = u32::from_le_bytes(sides[..4].try_into().unwrap());
        let height = u32::from_le_bytes(sides[4..].try_into().unwrap());
        let mut rgb = vec![0; (width * height * 3) as usize];
        self.output.read_exact(&mut rgb).unwrap();
        (2, Some((width, height, rgb)))
    }

    /// Ends the input; the exit code.
    fn end(mut self) -> Option<i32> {
        drop(self.input.take());
        self.child.wait().unwrap().code()
    }
}

#[test]
#[ignore = "needs Cisco's library on this computer (HOTEND_TEST_OPENH264)"]
fn the_stream_mode_decodes_a_moving_stream_inside_the_decoder_profile() {
    let library = library();
    let size = Size {
        width_mbs: 8,
        height_mbs: 6,
    };
    let mut stream = Moving::new(size, 30, 3);
    let mut helper = Streaming::start(&library);
    let mut coded = std::collections::VecDeque::new();
    let (mut shown, mut decoded, mut refused) = (0, 0, 0);
    for at in 0..330 {
        let (units, key) = stream.next_picture();
        let picture = if key {
            annex_b([&high_sps(size), &pps()].into_iter().chain(&units))
        } else {
            annex_b(&units)
        };
        // One dependent picture arrives as no picture at all.
        let spoiled = at == 100;
        let wanted = at % 2 == 0;
        let picture = if spoiled {
            vec![0, 0, 0, 1, 0x41, 0xFF, 0xFF]
        } else {
            picture
        };
        let (status, given) = helper.feed(&picture, u8::from(key) | u8::from(wanted) << 1);
        if !(100..120).contains(&at) {
            coded.push_back(stream.luma.clone());
        }
        match status {
            2 => {
                let (width, height, rgb) = given.unwrap();
                assert_eq!((width, height), (128, 96));
                let coded = coded.pop_front().unwrap();
                for (mb, luma) in coded.iter().enumerate() {
                    let pixel = (mb / 8 * 16 + 7) * 128 + mb % 8 * 16 + 7;
                    let expected = (f64::from(*luma) - 16.0) * 255.0 / 219.0;
                    let grey = f64::from(rgb[pixel * 3]);
                    assert!(
                        (grey - expected).abs() <= 2.0,
                        "picture {at}: {grey}, {expected}"
                    );
                }
                shown += 1;
            }
            3 => {
                coded.pop_front();
                decoded += 1;
            }
            4 => {}
            5 => {
                assert!((100..120).contains(&at), "picture {at} was refused");
                coded.clear();
                refused += 1;
            }
            other => panic!("status {other}"),
        }
    }
    // The spoiled picture and all that build on it, up to the next key picture.
    assert_eq!(refused, 20);
    assert!(
        shown + decoded >= 330 - 20 - 3,
        "{shown} shown, {decoded} decoded"
    );
    assert!(shown >= 150);
    assert_eq!(helper.end(), Some(0));
}

/// What one picture of a stream the camera's size costs, printed. Run it with the release
/// helper (`HOTEND_TEST_DECODE`) for figures that mean something.
#[test]
#[ignore = "needs Cisco's library on this computer (HOTEND_TEST_OPENH264); prints times"]
fn what_a_picture_of_the_cameras_size_costs() {
    let library = library();
    let pictures = stream(&library, (1920, 1088), 90, 30);
    let mut helper = Streaming::start(&library);
    let (mut plain, mut handed) = (Vec::new(), Vec::new());
    for (at, picture) in pictures.iter().enumerate() {
        let key = at % 30 == 0;
        let wanted = at % 3 == 0;
        let began = std::time::Instant::now();
        let (status, _) = helper.feed(picture, u8::from(key) | u8::from(wanted) << 1);
        let took = began.elapsed().as_secs_f64() * 1000.0;
        match status {
            2 => handed.push(took),
            3 => plain.push(took),
            // The first one is held: each call gives the picture before.
            4 if at == 0 => {}
            other => panic!("picture {at}: status {other}"),
        }
    }
    let mean = |times: &[f64]| times.iter().sum::<f64>() / times.len() as f64;
    let most = |times: &[f64]| times.iter().copied().fold(0.0, f64::max);
    println!(
        "1920x1088, mean picture {} bytes: decoded only {:.1} ms (most {:.1}), decoded, reduced \
         and handed over {:.1} ms (most {:.1})",
        pictures.iter().map(Vec::len).sum::<usize>() / pictures.len(),
        mean(&plain),
        most(&plain),
        mean(&handed),
        most(&handed)
    );
    assert_eq!(helper.end(), Some(0));
}
