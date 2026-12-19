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
//! The core decodes none of what comes back. Each file is read under a byte cap and walked by
//! the lengths its own structure states: a sent form may hold only a JFIF header, tables, one
//! frame header and its scan, ending with the end marker; the preview only the chunks IHDR,
//! IDAT and IEND, with nothing after IEND. Anything else, such as a metadata segment, a
//! comment or a text chunk, fails the file. The size its header states is checked against the
//! size the engine reported and the side asked for; a file that fails is not used.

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
const WALL_SECONDS: u64 = 180;
/// The largest normal form and the largest fine form: the engine steps a form down in quality
/// to fit, and no larger file is taken back. Both fit, as base64, under the smallest
/// per-picture limit a provider documents: Anthropic's 10 MB of base64 per image
/// (<https://platform.claude.com/docs/en/build-with-claude/vision>, read 2026-12-07); OpenAI
/// (<https://developers.openai.com/api/docs/guides/images-vision>) and Gemini
/// (<https://aistudio.google.com/docs/image-understanding>) state limits per request only,
/// which the history's byte budget keeps a request under.
pub const MAX_NORMAL_BYTES: u64 = 1536 * 1024;
pub const MAX_FINE_BYTES: u64 = 3 * 1024 * 1024;
/// The largest preview taken back: a 1,024-pixel PNG, uncompressed, and more.
const MAX_PREVIEW_BYTES: u64 = 4 * 1024 * 1024 + 64 * 1024;
/// The name the picked bytes have in the job folder.
const JOB_INPUT: &str = "input.bin";
/// The names tiles have in the job folder, in their order.
const TILE_NAMES: [&str; MAX_TILES] = [
    "tile-00.bin",
    "tile-01.bin",
    "tile-02.bin",
    "tile-03.bin",
    "tile-04.bin",
    "tile-05.bin",
    "tile-06.bin",
    "tile-07.bin",
    "tile-08.bin",
    "tile-09.bin",
    "tile-10.bin",
    "tile-11.bin",
    "tile-12.bin",
    "tile-13.bin",
    "tile-14.bin",
    "tile-15.bin",
];
/// The most pictures laid out in one ([`redraw_tiles`]).
pub const MAX_TILES: usize = 16;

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
    /// The JPEG quality of the normal form and of the fine form.
    pub quality: u8,
    pub fine_quality: u8,
    /// The colour sampling of the fine form: `4:4:4`, or `4:2:0` for a picture too busy for
    /// it.
    pub fine_subsampling: String,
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
        "too_busy" => {
            "That picture holds too much fine detail to be sent: choose a simpler or smaller one."
        }
        _ => "That picture could not be read whole: choose another one.",
    }
}

const TOO_LARGE: &str = "That file is too large: choose a picture of at most 64 MB.";

/// Hands the picked bytes to the engine to be drawn again and checks what comes back.
///
/// The job folder, which holds the picked bytes as `input.bin`, is the job runner's: it is
/// removed when the job is done, whether the picture was drawn, refused, the job failed or
/// it ran out of time. A job that crashed has its folder removed too, and of a `picture` job
/// the crash record keeps no input (`crate::jobs`). Nothing of the picked file stays.
pub async fn redraw(
    jobs: &JobRunner,
    scope: &JobScope,
    bytes: Vec<u8>,
    sides: Sides,
) -> Result<Redrawn, RedrawError> {
    if bytes.len() as u64 > MAX_PICKED_BYTES {
        return Err(RedrawError::Refused(TOO_LARGE));
    }
    draw(
        jobs,
        scope,
        vec![(JOB_INPUT, JobFile::Bytes(bytes))],
        None,
        sides,
    )
    .await
}

/// Lays out 2 to [`MAX_TILES`] pictures in one, left to right and top to bottom in their
/// order, in rows of `columns` parted by a thin white gap, and draws that again as one picture
/// is: the engine reads each tile as it reads a picked file, so nothing of a tile's file but
/// its pixels stays. Nothing else is drawn into the picture.
pub async fn redraw_tiles(
    jobs: &JobRunner,
    scope: &JobScope,
    tiles: Vec<Vec<u8>>,
    columns: u32,
    sides: Sides,
) -> Result<Redrawn, RedrawError> {
    if !(2..=MAX_TILES).contains(&tiles.len()) || columns == 0 || columns as usize > tiles.len() {
        return Err(RedrawError::Untrusted(
            "the tiles asked for are not 2 to 16",
        ));
    }
    if tiles.iter().map(|tile| tile.len() as u64).sum::<u64>() > MAX_PICKED_BYTES {
        return Err(RedrawError::Refused(TOO_LARGE));
    }
    let names: Vec<String> = TILE_NAMES[..tiles.len()]
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    let files = TILE_NAMES
        .iter()
        .zip(tiles)
        .map(|(name, bytes)| (*name, JobFile::Bytes(bytes)))
        .collect();
    draw(jobs, scope, files, Some((names, columns)), sides).await
}

async fn draw(
    jobs: &JobRunner,
    scope: &JobScope,
    files: Vec<(&str, JobFile)>,
    tiles: Option<(Vec<String>, u32)>,
    sides: Sides,
) -> Result<Redrawn, RedrawError> {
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
        max_bytes: MAX_NORMAL_BYTES,
        fine_max_bytes: MAX_FINE_BYTES,
        columns: tiles.as_ref().map(|(_, columns)| *columns),
        tiles: tiles.map(|(names, _)| names),
        limits: EngineLimits {
            wall_seconds: WALL_SECONDS,
            ..EngineLimits::default()
        },
    });
    let job = jobs.run(scope, &request, files).await?;
    if let Some(reason) = &job.result.picture_refused {
        return Err(RedrawError::Refused(refusal_message(reason)));
    }
    let Some(out) = job.result.picture.clone() else {
        return Err(RedrawError::Refused(refusal_message("not_a_picture")));
    };
    if out.quality > QUALITY || out.fine_quality > QUALITY {
        return Err(RedrawError::Untrusted(
            "a form is reported at a higher quality than asked for",
        ));
    }
    let read = |path: &str, cap: u64| {
        job.read_artifact(path, cap)
            .map_err(|_| RedrawError::Untrusted("a drawn file could not be read whole"))
    };
    let normal = checked(
        read(&out.normal, MAX_NORMAL_BYTES)?,
        Kind::Jpeg,
        (out.width, out.height),
        sides.side,
    )?;
    let fine = checked(
        read(&out.fine, MAX_FINE_BYTES)?,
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
        quality: out.quality,
        fine_quality: out.fine_quality,
        fine_subsampling: out.fine_subsampling,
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
        Kind::Jpeg => jpeg_frame(&bytes),
        Kind::Png => png_frame(&bytes),
    }
    .map_err(RedrawError::Untrusted)?;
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

const NOT_THE_KIND: &str = "a drawn file is not of the kind asked for";
const MORE_THAN_PIXELS: &str = "a drawn file holds more than its pixels";
const NOT_WHOLE: &str = "a drawn file is not whole";

/// The width and height a JPEG states in its frame header (ITU-T T.81 B.2.2), read without
/// decoding, when the file holds its pixels alone, as the engine writes it: first a plain JFIF
/// header (APP0 of length 16, no thumbnail), then only quantization and Huffman tables (DQT,
/// DHT), a restart interval (DRI) and one baseline frame header (SOF0), then one scan. In the
/// scan's data a byte FF is followed only by 00 or a restart marker, until the end marker,
/// which is the last two bytes. Any other segment anywhere, such as metadata (APP1 to APP15),
/// a comment (COM), a progressive frame or a second scan, fails the file.
pub(crate) fn jpeg_frame(data: &[u8]) -> Result<(u32, u32), &'static str> {
    if data.len() < 4 || data[..3] != [0xFF, 0xD8, 0xFF] {
        return Err(NOT_THE_KIND);
    }
    if data[data.len() - 2..] != [0xFF, 0xD9] {
        return Err(NOT_WHOLE);
    }
    let mut frame = None;
    let mut at = 2;
    let scan = loop {
        if at + 4 > data.len() || data[at] != 0xFF {
            return Err(NOT_WHOLE);
        }
        let marker = data[at + 1];
        let length = usize::from(u16::from_be_bytes([data[at + 2], data[at + 3]]));
        if length < 2 || at + 2 + length > data.len() {
            return Err(NOT_WHOLE);
        }
        match marker {
            0xE0 if at == 2 => {
                if length != 16 || &data[at + 4..at + 9] != b"JFIF\0" {
                    return Err(MORE_THAN_PIXELS);
                }
            }
            _ if at == 2 => return Err(NOT_WHOLE),
            0xDB | 0xC4 | 0xDD => {}
            0xC0 => {
                if frame.is_some() || length < 7 {
                    return Err(NOT_WHOLE);
                }
                let height = u16::from_be_bytes([data[at + 5], data[at + 6]]);
                let width = u16::from_be_bytes([data[at + 7], data[at + 8]]);
                frame = Some((u32::from(width), u32::from(height)));
            }
            0xDA => break at + 2 + length,
            _ => return Err(MORE_THAN_PIXELS),
        }
        at += 2 + length;
    };
    let frame = frame.ok_or(NOT_WHOLE)?;
    let end = data.len() - 2;
    let mut at = scan;
    while at < end {
        if data[at] == 0xFF {
            match data.get(at + 1) {
                Some(0x00 | 0xD0..=0xD7) => at += 2,
                _ => return Err(MORE_THAN_PIXELS),
            }
        } else {
            at += 1;
        }
    }
    // The end marker's own FF was not taken as part of a pair.
    if at == end {
        Ok(frame)
    } else {
        Err(MORE_THAN_PIXELS)
    }
}

/// The width and height a PNG states in its IHDR chunk, read without decoding, when the file
/// holds its pixels alone: the chunks walked by their lengths are IHDR first, then IDAT, then
/// an empty IEND, each inside the file, and nothing after IEND. Any other chunk, such as text
/// (tEXt, iTXt, zTXt), metadata (eXIf) or a colour profile (iCCP), fails the file.
fn png_frame(data: &[u8]) -> Result<(u32, u32), &'static str> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 8 || &data[..8] != SIGNATURE {
        return Err(NOT_THE_KIND);
    }
    let mut size = None;
    let mut pixels = false;
    let mut at = 8;
    loop {
        if at + 12 > data.len() {
            return Err(NOT_WHOLE);
        }
        let length = u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let Some(end) = usize::try_from(length)
            .ok()
            .and_then(|length| (at + 12).checked_add(length))
            .filter(|end| *end <= data.len())
        else {
            return Err(NOT_WHOLE);
        };
        match &data[at + 4..at + 8] {
            b"IHDR" if at == 8 && length == 13 => {
                let word = |from: usize| {
                    u32::from_be_bytes([data[from], data[from + 1], data[from + 2], data[from + 3]])
                };
                size = Some((word(at + 8), word(at + 12)));
            }
            b"IDAT" if size.is_some() => pixels = true,
            b"IEND" if pixels && length == 0 => {
                return match size {
                    Some(size) if end == data.len() => Ok(size),
                    _ => Err(MORE_THAN_PIXELS),
                };
            }
            b"IHDR" | b"IDAT" | b"IEND" => return Err(NOT_WHOLE),
            _ => return Err(MORE_THAN_PIXELS),
        }
        at = end;
    }
}

/// The width and height a PNG states, when it holds its pixels alone ([`png_frame`]).
pub(crate) fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    png_frame(data).ok()
}

#[cfg(test)]
#[path = "redraw_tests.rs"]
pub(crate) mod tests;
