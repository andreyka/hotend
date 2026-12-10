//! `hotend-decode <library> <job> [small]`: decodes one key picture of the printer camera.
//! `hotend-decode --stream <library>`: decodes the pictures of one connection to it, one after
//! another, for the watch view ([`stream`]).
//!
//! The core runs this program in the sandbox's `decoder` profile (no network, no other
//! process or thread, read access to the library and itself, write access to the job folder
//! only). It reads `<job>/input.h264` (the parameter sets and one key picture, Annex B
//! bytes), loads the decoder file at `<library>` (Cisco's OpenH264 build), decodes on one
//! thread, and writes the picture as `<job>/frame.png`. With `small`, for the watch view, it
//! writes `<job>/frame.rgb` instead: the picture reduced to at most [`SMALL_SIDE`] on its long
//! side, as its width and height (two little-endian 32-bit words) and its 8-bit RGB rows,
//! nothing else. It reports through its exit code only, from the closed list in [`exit`], which `hotend_core::camera::exit` repeats.
//!
//! The library is used only when its SHA-256 is [`OPENH264_SHA256`], the value the core
//! pins; that check decides. The openh264 crate then compares the file with its own list of
//! Cisco's published builds, a second check that never replaces the first.

#![forbid(unsafe_code)]

mod stream;

use std::io::{Read, Write};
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
/// The long side of a small picture, as `hotend_core::camera::SMALL_SIDE`.
const SMALL_SIDE: usize = 1024;
/// The argument that asks for a small picture.
const SMALL: &str = "small";
/// The argument that asks for the stream mode.
const STREAM: &str = "--stream";

/// The exit codes, a closed list; `hotend_core::camera::exit` has the same numbers.
pub mod exit {
    /// A picture was decoded and written as `frame.png` (or `frame.rgb`); the stream mode's
    /// input ended.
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
        [mode, library] if mode == STREAM => stream::run(Path::new(library)),
        [library, job] => run(Path::new(library), Path::new(job), false),
        [library, job, small] if small == SMALL => run(Path::new(library), Path::new(job), true),
        _ => Err(exit::USAGE),
    };
    let code = code.err().unwrap_or(exit::DECODED);
    std::process::exit(code);
}

/// One decoded picture, as 8-bit RGB rows.
struct Frame {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

fn run(library: &Path, job: &Path, small: bool) -> Result<(), i32> {
    let input = read_regular(&job.join("input.h264"), MAX_STILL_BYTES).ok_or(exit::USAGE)?;
    let output = job.join(if small { "frame.rgb" } else { "frame.png" });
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
    if small {
        write_rgb(&output, &reduced(frame))
    } else {
        write_png(&output, &frame)
    }
}

/// `frame` with its long side at most [`SMALL_SIDE`], each pixel the mean of the area it
/// covers; a smaller picture as it is.
fn reduced(frame: Frame) -> Frame {
    let long = frame.width.max(frame.height);
    if long <= SMALL_SIDE {
        return frame;
    }
    let side = |side: usize| ((side * SMALL_SIDE + long / 2) / long).max(1);
    let (width, height) = (side(frame.width), side(frame.height));
    let (across, down) = (spans(frame.width, width), spans(frame.height, height));
    // Rows first: each value is a sum of weights that add up to the picture's width.
    let mut rows = vec![0u64; width * frame.height * 3];
    for (source, row) in frame
        .rgb
        .chunks_exact(frame.width * 3)
        .zip(rows.chunks_exact_mut(width * 3))
    {
        for (pixel, span) in row.chunks_exact_mut(3).zip(&across) {
            for (column, weight) in span {
                for (channel, value) in pixel.iter_mut().enumerate() {
                    *value += weight * u64::from(source[column * 3 + channel]);
                }
            }
        }
    }
    let whole = (frame.width * frame.height) as u64;
    let mut rgb = Vec::with_capacity(width * height * 3);
    let mut sums = vec![0u64; width * 3];
    for span in &down {
        sums.fill(0);
        for (row, weight) in span {
            let row = &rows[row * width * 3..(row + 1) * width * 3];
            for (sum, value) in sums.iter_mut().zip(row) {
                *sum += weight * value;
            }
        }
        rgb.extend(
            sums.iter()
                .map(|sum| u8::try_from((sum + whole / 2) / whole).unwrap_or(u8::MAX)),
        );
    }
    Frame { width, height, rgb }
}

/// For each of `to` places, the source places it covers and how much of each, when `from`
/// places are laid over `to`; the weights of one place add up to `from`.
fn spans(from: usize, to: usize) -> Vec<Vec<(usize, u64)>> {
    (0..to)
        .map(|place| {
            let (start, end) = (place * from, (place + 1) * from);
            (start / to..end.div_ceil(to))
                .map(|at| {
                    let covered = end.min((at + 1) * to) - start.max(at * to);
                    (at, covered as u64)
                })
                .collect()
        })
        .collect()
}

/// The width and the height, then the rows.
fn write_rgb(path: &Path, frame: &Frame) -> Result<(), i32> {
    let mut bytes = Vec::with_capacity(8 + frame.rgb.len());
    for side in [frame.width, frame.height] {
        let side = u32::try_from(side).map_err(|_| exit::TOO_LARGE)?;
        bytes.extend_from_slice(&side.to_le_bytes());
    }
    bytes.extend_from_slice(&frame.rgb);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| exit::USAGE)?;
    file.write_all(&bytes).map_err(|_| exit::USAGE)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_picture_is_reduced_by_area_and_a_small_one_is_left() {
        let width = 1920;
        let height = 1080;
        // The left half dark, the right half light.
        let rgb = (0..width * height)
            .flat_map(|at| [if at % width < width / 2 { 10 } else { 250 }, 77, 0])
            .collect();
        let small = reduced(Frame { width, height, rgb });
        assert_eq!((small.width, small.height), (1024, 576));
        assert_eq!(small.rgb.len(), 1024 * 576 * 3);
        for row in small.rgb.chunks_exact(1024 * 3) {
            assert_eq!(row[..3], [10, 77, 0]);
            assert_eq!(row[511 * 3..512 * 3], [10, 77, 0]);
            assert_eq!(row[512 * 3..513 * 3], [250, 77, 0]);
            assert_eq!(row[1023 * 3..], [250, 77, 0]);
        }
        let rgb = vec![5; 1024 * 2 * 3];
        let same = reduced(Frame {
            width: 2,
            height: 1024,
            rgb: rgb.clone(),
        });
        assert_eq!((same.width, same.height), (2, 1024));
        assert_eq!(same.rgb, rgb);
    }

    #[test]
    fn a_thin_picture_keeps_at_least_one_column_and_weights_add_up() {
        let thin = reduced(Frame {
            width: 1,
            height: 4096,
            rgb: vec![200; 4096 * 3],
        });
        assert_eq!((thin.width, thin.height), (1, 1024));
        assert!(thin.rgb.iter().all(|value| *value == 200));
        for (from, to) in [(1920, 1024), (1088, 580), (4096, 1024), (1025, 1024)] {
            for span in spans(from, to) {
                let sum: u64 = span.iter().map(|(_, weight)| weight).sum();
                assert_eq!(sum, from as u64, "{from} to {to}");
                assert!(span.iter().all(|(at, _)| *at < from));
            }
        }
    }
}
