//! The stream mode: one decoder kept for the pictures of one camera connection, fed whole
//! pictures in order over stdin and answering each over stdout. It needs no writable folder.
//!
//! In, per picture: its length in bytes (little-endian 32-bit), one byte of flags
//! ([`KEY`], [`WANTED`]), then the picture (Annex B; a key picture with its parameter sets
//! first). Out: [`status::READY`] once, when the library is loaded, then one status byte per
//! picture; after [`status::PICTURE`] follow the width and the height (two little-endian
//! 32-bit words) and exactly width times height times three bytes, the picture's 8-bit RGB
//! rows, reduced as for the small form. The program ends when stdin ends.
//!
//! Two things about the decoder shape this mode:
//!
//! - It is never asked to hand over what it still holds after a picture. For a stream that
//!   states its pictures' order, that request makes the library keep the picture's memory for
//!   good: after three pictures there is none left, and the rest is refused up to the next
//!   key picture. Left alone, it gives each picture back by itself, at most one picture late.
//!   So an answer may carry the picture before the one just read.
//! - After a refusal it has forgotten the parameter sets and the pictures the next ones build
//!   on. A new decoder is made, and everything up to the next key picture is refused unread.

use std::io::{Read, Write};
use std::path::Path;

use openh264::decoder::{Decoder, DecoderConfig, Flush};

use crate::{MAX_STILL_BYTES, exit, frame_of, load, reduced};

/// The flag of a key picture.
pub const KEY: u8 = 1;
/// The flag of a picture after which a decoded one is handed over.
pub const WANTED: u8 = 2;

/// The status bytes, a closed list; `hotend-core`'s `camera_video` has the same numbers.
pub mod status {
    /// The library is loaded: pictures may come.
    pub const READY: u8 = 1;
    /// A picture follows.
    pub const PICTURE: u8 = 2;
    /// A picture was decoded, and none was wanted.
    pub const DECODED: u8 = 3;
    /// The decoder gave no picture yet.
    pub const NOTHING: u8 = 4;
    /// The decoder refused the picture, or it depends on one that was refused.
    pub const REFUSED: u8 = 5;
}

pub fn run(library: &Path) -> Result<(), i32> {
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut decoder = Some(decoder(library)?);
    answer(&mut output, &[status::READY])?;
    let mut picture = Vec::new();
    while let Some(flags) = next(&mut input, &mut picture)? {
        let key = flags & KEY != 0;
        if key && decoder.is_none() {
            decoder = Some(self::decoder(library)?);
        }
        let Some(current) = decoder.as_mut() else {
            answer(&mut output, &[status::REFUSED])?;
            continue;
        };
        let given = match current.decode(&picture) {
            Ok(None) => Ok(None),
            Ok(Some(_)) if flags & WANTED == 0 => {
                answer(&mut output, &[status::DECODED])?;
                continue;
            }
            Ok(Some(yuv)) => frame_of(&yuv).map(|frame| Some(reduced(frame))),
            Err(_) => Err(exit::DECODER_REFUSED),
        };
        match given {
            Ok(Some(frame)) => {
                let mut head = vec![status::PICTURE];
                for side in [frame.width, frame.height] {
                    let side = u32::try_from(side).map_err(|_| exit::TOO_LARGE)?;
                    head.extend_from_slice(&side.to_le_bytes());
                }
                output.write_all(&head).map_err(|_| exit::USAGE)?;
                answer(&mut output, &frame.rgb)?;
            }
            Ok(None) => answer(&mut output, &[status::NOTHING])?,
            Err(_) => {
                decoder = None;
                answer(&mut output, &[status::REFUSED])?;
            }
        }
    }
    Ok(())
}

fn decoder(library: &Path) -> Result<Decoder, i32> {
    let config = DecoderConfig::new().flush_after_decode(Flush::NoFlush);
    Decoder::with_api_config(load(library)?, config).map_err(|_| exit::LIBRARY_REFUSED)
}

fn answer(output: &mut impl Write, bytes: &[u8]) -> Result<(), i32> {
    output
        .write_all(bytes)
        .and_then(|()| output.flush())
        .map_err(|_| exit::USAGE)
}

/// Reads the next picture into `picture`; its flags, or none when the input ended between two
/// pictures. An unknown flag, no picture at all, one over [`MAX_STILL_BYTES`] and an input
/// that ends within a picture are usage errors.
fn next(input: &mut impl Read, picture: &mut Vec<u8>) -> Result<Option<u8>, i32> {
    let mut head = Vec::with_capacity(5);
    input
        .take(5)
        .read_to_end(&mut head)
        .map_err(|_| exit::USAGE)?;
    let [a, b, c, d, flags] = head[..] else {
        return if head.is_empty() {
            Ok(None)
        } else {
            Err(exit::USAGE)
        };
    };
    let length = u64::from(u32::from_le_bytes([a, b, c, d]));
    if length == 0 || length > MAX_STILL_BYTES || flags & !(KEY | WANTED) != 0 {
        return Err(exit::USAGE);
    }
    picture.clear();
    let read = input
        .take(length)
        .read_to_end(picture)
        .map_err(|_| exit::USAGE)?;
    if read as u64 != length {
        return Err(exit::USAGE);
    }
    Ok(Some(flags))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(length: u32, flags: u8, bytes: &[u8]) -> Vec<u8> {
        let mut out = length.to_le_bytes().to_vec();
        out.push(flags);
        out.extend_from_slice(bytes);
        out
    }

    #[test]
    fn pictures_are_read_one_after_another_until_the_input_ends() {
        let mut input = piece(3, KEY | WANTED, b"abc");
        input.extend(piece(1, 0, b"d"));
        let mut input = input.as_slice();
        let mut picture = Vec::new();
        assert_eq!(next(&mut input, &mut picture), Ok(Some(3)));
        assert_eq!(picture, b"abc");
        assert_eq!(next(&mut input, &mut picture), Ok(Some(0)));
        assert_eq!(picture, b"d");
        assert_eq!(next(&mut input, &mut picture), Ok(None));
    }

    #[test]
    fn a_wrong_length_an_unknown_flag_and_a_cut_input_are_usage_errors() {
        for input in [
            piece(0, KEY, b""),
            piece(MAX_STILL_BYTES as u32 + 1, KEY, b"abc"),
            piece(3, 4, b"abc"),
            piece(4, KEY, b"abc"),
            vec![1, 0],
        ] {
            let mut picture = Vec::new();
            assert_eq!(next(&mut input.as_slice(), &mut picture), Err(exit::USAGE));
        }
    }
}
