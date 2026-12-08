//! `hotend-decode <library> <job>`: decodes one key picture of the printer camera.
//!
//! The core runs this program in the sandbox's `decoder` profile (no network, no other
//! process or thread, read access to the library and itself, write access to the job folder
//! only). It reads `<job>/input.h264` (the parameter sets and one key picture, Annex B
//! bytes), loads the decoder file at `<library>` (Cisco's OpenH264 build), decodes on one
//! thread, and writes the picture as `<job>/frame.png`. It reports through its exit code
//! only, from the closed list in [`exit`], which `hotend_core::camera::exit` repeats.
//!
//! The library is used only when its SHA-256 is [`OPENH264_SHA256`], the value the core
//! pins; that check decides. The openh264 crate then compares the file with its own list of
//! Cisco's published builds, a second check that never replaces the first.

#![forbid(unsafe_code)]

use std::io::Read;
use std::path::Path;

use openh264::OpenH264API;
use openh264::decoder::{DecodedYUV, Decoder, DecoderConfig};
use openh264::formats::YUVSource;
use sha2::{Digest, Sha256};

/// The SHA-256 of Cisco's `libopenh264-2.7.0-linux64.8.so`, as `hotend_core::camera` pins it.
pub const OPENH264_SHA256: &str =
    "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3";
/// The largest input read, as `hotend_core::camera::MAX_STILL_BYTES`.
const MAX_STILL_BYTES: u64 = 4 * 1024 * 1024;
/// The largest library file read.
const MAX_LIBRARY_BYTES: u64 = 16 * 1024 * 1024;
/// The largest side of a picture written, as `hotend_core::camera::MAX_SIDE`.
const MAX_SIDE: usize = 4096;

/// The exit codes, a closed list; `hotend_core::camera::exit` has the same numbers.
pub mod exit {
    /// A picture was decoded and written as `frame.png`.
    pub const DECODED: i32 = 0;
    /// The input held no whole picture.
    pub const NO_PICTURE: i32 = 10;
    /// The decoder refused the input.
    pub const DECODER_REFUSED: i32 = 11;
    /// The library could not be loaded, or is not one the helper accepts.
    pub const LIBRARY_REFUSED: i32 = 12;
    /// The picture is larger than `MAX_SIDE` on a side.
    pub const TOO_LARGE: i32 = 13;
    /// The helper was called wrongly, or could not read or write its job folder.
    pub const USAGE: i32 = 2;
}

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let code = match args.as_slice() {
        [library, job] => match run(Path::new(library), Path::new(job)) {
            Ok(()) => exit::DECODED,
            Err(code) => code,
        },
        _ => exit::USAGE,
    };
    std::process::exit(code);
}

/// One decoded picture, as 8-bit RGB rows.
struct Frame {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

fn run(library: &Path, job: &Path) -> Result<(), i32> {
    let input = read_regular(&job.join("input.h264"), MAX_STILL_BYTES).ok_or(exit::USAGE)?;
    let output = job.join("frame.png");
    if std::fs::symlink_metadata(&output).is_ok() {
        return Err(exit::USAGE);
    }
    let api = load(library)?;
    if input.is_empty() {
        return Err(exit::NO_PICTURE);
    }
    let mut decoder =
        Decoder::with_api_config(api, DecoderConfig::new()).map_err(|_| exit::LIBRARY_REFUSED)?;
    let frame = picture(&mut decoder, &input)?.ok_or(exit::NO_PICTURE)?;
    write_png(&output, &frame)
}

/// The library, loaded only when its SHA-256 is the pinned one (the deciding check) and the
/// openh264 crate knows it as one of Cisco's builds (the second check).
fn load(library: &Path) -> Result<OpenH264API, i32> {
    let bytes = read_regular(library, MAX_LIBRARY_BYTES).ok_or(exit::LIBRARY_REFUSED)?;
    if sha256_hex(&bytes) != OPENH264_SHA256 {
        return Err(exit::LIBRARY_REFUSED);
    }
    OpenH264API::from_blob_path(library).map_err(|_| exit::LIBRARY_REFUSED)
}

/// The latest picture of `input`, flushing the decoder when the input gave none at once.
fn picture(decoder: &mut Decoder, input: &[u8]) -> Result<Option<Frame>, i32> {
    let first = match decoder.decode(input) {
        Ok(Some(yuv)) => Some(frame_of(&yuv)?),
        Ok(None) => None,
        Err(_) => return Err(exit::DECODER_REFUSED),
    };
    if first.is_some() {
        return Ok(first);
    }
    let rest = decoder
        .flush_remaining()
        .map_err(|_| exit::DECODER_REFUSED)?;
    rest.last().map(frame_of).transpose()
}

fn frame_of(yuv: &DecodedYUV<'_>) -> Result<Frame, i32> {
    let (width, height) = yuv.dimensions();
    if width == 0 || height == 0 {
        return Err(exit::NO_PICTURE);
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(exit::TOO_LARGE);
    }
    let mut rgb = vec![0; width * height * 3];
    yuv.write_rgb8(&mut rgb);
    Ok(Frame { width, height, rgb })
}

fn write_png(path: &Path, frame: &Frame) -> Result<(), i32> {
    let width = u32::try_from(frame.width).map_err(|_| exit::TOO_LARGE)?;
    let height = u32::try_from(frame.height).map_err(|_| exit::TOO_LARGE)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| exit::USAGE)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|_| exit::USAGE)?;
    writer
        .write_image_data(&frame.rgb)
        .map_err(|_| exit::USAGE)?;
    writer.finish().map_err(|_| exit::USAGE)
}

/// A regular file of at most `cap` bytes, never through a link.
fn read_regular(path: &Path, cap: u64) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > cap {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(cap + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= cap).then_some(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
