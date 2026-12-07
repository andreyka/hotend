//! A picture a person picked, drawn again by the engine in the sandbox, and what comes back
//! checked as untrusted.
//!
//! The picked bytes go into a job folder of their own as `input.bin`; the file's name never
//! goes there, and the job sees nothing else of this computer's files. The engine
//! (`python/hotend_engine/picture.py`) decodes them under Pillow's pixel cap and the job's
//! limits on time and size, and writes the picture again from its pixels alone: two sent
//! forms, JPEG, with the longer side at most [`Sides::side`] and [`Sides::fine_side`], and a
//! PNG preview of at most [`Sides::preview_side`]. A refusal is one of the engine's closed
//! list and is worded here; nothing of the file is said.
//!
//! The core decodes none of what comes back. Each file is read under a byte cap, and its
//! signature and the size its header states are checked against the size the engine
//! reported and the side asked for; a file that fails is not used.

use crate::engine::{EngineLimits, EngineRequest, PictureRequest};
use crate::jobs::{JobError, JobFile, JobRunner, JobScope};
use crate::util::sha256_hex;

/// The largest file a person may pick.
pub const MAX_PICKED_BYTES: u64 = 64 * 1024 * 1024;
/// The most pixels a picked file's header may claim; more is refused before decoding.
pub const MAX_PIXELS: u64 = 40_000_000;
/// The JPEG quality of the sent forms.
pub const QUALITY: u8 = 88;
/// How long the engine may take to draw one picture again.
const WALL_SECONDS: u64 = 60;
/// The largest sent form taken back: a 4,096-pixel JPEG of a busy photo, and more.
const MAX_FORM_BYTES: u64 = 12 * 1024 * 1024;
/// The largest preview taken back: a 1,024-pixel PNG, uncompressed, and more.
const MAX_PREVIEW_BYTES: u64 = 4 * 1024 * 1024 + 64 * 1024;
/// The name the picked bytes have in the job folder.
const JOB_INPUT: &str = "input.bin";

/// The longer sides asked for: of the normal form, the fine form and the preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sides {
    pub side: u32,
    pub fine_side: u32,
    pub preview_side: u32,
}

/// One file drawn again, checked, with its SHA-256.
#[derive(Clone, PartialEq, Eq)]
pub struct Drawn {
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}

impl std::fmt::Debug for Drawn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Drawn")
            .field("bytes", &self.bytes.len())
            .field("sha256", &self.sha256)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

/// A picked picture drawn again: the two sent forms (JPEG) and the preview (PNG).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redrawn {
    pub normal: Drawn,
    pub fine: Drawn,
    pub preview: Drawn,
    /// The format the file was read as: `jpeg`, `png`, `webp` or `gif`.
    pub source_format: String,
    /// Whether the file was animated; only its first picture was taken.
    pub animated: bool,
}

/// Why a picked file was not drawn again.
#[derive(Debug, thiserror::Error)]
pub enum RedrawError {
    /// Said to the person as it is; nothing from the file.
    #[error("{0}")]
    Refused(&'static str),
    #[error(transparent)]
    Job(#[from] JobError),
    /// What the engine handed back is not what was asked for (a fixed sentence).
    #[error("the picture drawn again is not what was asked for: {0}")]
    Untrusted(&'static str),
}

/// What the person is told for each of the engine's refusals.
pub fn refusal_message(reason: &str) -> &'static str {
    match reason {
        "format" => {
            "That file is not a picture Hotend takes: choose a JPEG, PNG, WebP or GIF picture."
        }
        "heif" => {
            "That is a HEIC or AVIF picture, which Hotend does not read: export it as JPEG or \
             PNG and pick that file."
        }
        "too_many_pixels" => "That picture is too large: choose one of at most 40 megapixels.",
        _ => "That picture could not be read whole: choose another one.",
    }
}

const TOO_LARGE: &str = "That file is too large: choose a picture of at most 64 MB.";

/// Hands the picked bytes to the engine to be drawn again and checks what comes back.
pub async fn redraw(
    jobs: &JobRunner,
    scope: &JobScope,
    bytes: Vec<u8>,
    sides: Sides,
) -> Result<Redrawn, RedrawError> {
    if bytes.len() as u64 > MAX_PICKED_BYTES {
        return Err(RedrawError::Refused(TOO_LARGE));
    }
    if !(sides.preview_side <= sides.side && sides.side <= sides.fine_side) {
        return Err(RedrawError::Untrusted(
            "the sides asked for are not in order",
        ));
    }
    let request = EngineRequest::Picture(PictureRequest {
        input_path: JOB_INPUT.to_owned(),
        side: sides.side,
        fine_side: sides.fine_side,
        preview_side: sides.preview_side,
        quality: QUALITY,
        max_pixels: MAX_PIXELS,
        limits: EngineLimits {
            wall_seconds: WALL_SECONDS,
            ..EngineLimits::default()
        },
    });
    let job = jobs
        .run(scope, &request, vec![(JOB_INPUT, JobFile::Bytes(bytes))])
        .await?;
    if let Some(reason) = &job.result.picture_refused {
        return Err(RedrawError::Refused(refusal_message(reason)));
    }
    let Some(out) = job.result.picture.clone() else {
        return Err(RedrawError::Refused(refusal_message("not_a_picture")));
    };
    let read = |path: &str, cap: u64| {
        job.read_artifact(path, cap)
            .map_err(|_| RedrawError::Untrusted("a drawn file could not be read whole"))
    };
    let normal = checked(
        read(&out.normal, MAX_FORM_BYTES)?,
        Kind::Jpeg,
        (out.width, out.height),
        sides.side,
    )?;
    let fine = checked(
        read(&out.fine, MAX_FORM_BYTES)?,
        Kind::Jpeg,
        (out.fine_width, out.fine_height),
        sides.fine_side,
    )?;
    let preview = checked(
        read(&out.preview, MAX_PREVIEW_BYTES)?,
        Kind::Png,
        (out.preview_width, out.preview_height),
        sides.preview_side,
    )?;
    agree(&normal, &fine, &preview)?;
    Ok(Redrawn {
        normal,
        fine,
        preview,
        source_format: out.source_format,
        animated: out.animated,
    })
}

/// The forms of one picture keep its proportion: the fine form is not smaller than the normal
/// one, and the preview not larger.
fn agree(normal: &Drawn, fine: &Drawn, preview: &Drawn) -> Result<(), RedrawError> {
    if fine.width < normal.width
        || fine.height < normal.height
        || preview.width > normal.width
        || preview.height > normal.height
    {
        return Err(RedrawError::Untrusted(
            "the forms of one picture do not agree",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Jpeg,
    Png,
}

/// A drawn file taken only when its signature is the kind asked for, its header states the
/// size the engine reported, and its longer side is within `side`.
fn checked(
    bytes: Vec<u8>,
    kind: Kind,
    reported: (u32, u32),
    side: u32,
) -> Result<Drawn, RedrawError> {
    let stated = match kind {
        Kind::Jpeg => jpeg_size(&bytes),
        Kind::Png => png_size(&bytes),
    }
    .ok_or(RedrawError::Untrusted(
        "a drawn file is not of the kind asked for",
    ))?;
    if stated != reported {
        return Err(RedrawError::Untrusted(
            "a drawn file states another size than the engine reported",
        ));
    }
    let (width, height) = stated;
    if width == 0 || height == 0 || width.max(height) > side {
        return Err(RedrawError::Untrusted(
            "a drawn file is larger than asked for",
        ));
    }
    Ok(Drawn {
        sha256: sha256_hex(&bytes),
        bytes,
        width,
        height,
    })
}

/// The width and height a JPEG states in its frame header (ITU-T T.81 B.2.2), read without
/// decoding: `None` when it is not a JPEG or has no frame header before its scan.
fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 4 || data[..3] != [0xFF, 0xD8, 0xFF] {
        return None;
    }
    let mut at = 2;
    while at + 4 <= data.len() {
        if data[at] != 0xFF {
            return None;
        }
        let marker = data[at + 1];
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if matches!(marker, 0xD0..=0xD7 | 0x01) {
            at += 2;
            continue;
        }
        let length = usize::from(u16::from_be_bytes([data[at + 2], data[at + 3]]));
        if length < 2 {
            return None;
        }
        if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            if at + 9 > data.len() {
                return None;
            }
            let height = u16::from_be_bytes([data[at + 5], data[at + 6]]);
            let width = u16::from_be_bytes([data[at + 7], data[at + 8]]);
            return Some((u32::from(width), u32::from(height)));
        }
        if matches!(marker, 0xDA | 0xD9) {
            return None;
        }
        at += 2 + length;
    }
    None
}

/// The width and height a PNG states in its first chunk, IHDR, read without decoding.
fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 24 || &data[..8] != SIGNATURE || data[8..12] != [0, 0, 0, 13] {
        return None;
    }
    if &data[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
    let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
    Some((width, height))
}

#[cfg(test)]
#[path = "redraw_tests.rs"]
mod tests;
