//! The camera's stills of a followed print: when one is taken, and where it is kept.
//!
//! When ([`StillPlan`]): a print the core follows ([`crate::printing::Follower`]) is looked
//! at after its first layer, then every `max(5 minutes, the print's length / 40)` (at most
//! [`MAX_INTERVAL_STILLS`] of those), at its last layer and at its end. The print's length is
//! the time seen so far plus the time the printer says is left. One report asks for at most
//! one still; nothing is asked once the end was asked for.
//!
//! Where: each still is drawn again in the sandbox ([`crate::redraw`]), as a person's picture
//! is, and only what the engine wrote is kept, under `<data>/camera/<job id>/`, apart from a
//! report's own pictures ([`crate::pictures`]):
//! - `<sha256>.jpg`, the normal form (1,568 pixels on the long edge at most), named by its
//!   SHA-256, which is also the still's id;
//! - `<sha256>.preview.png`, the preview the window shows;
//! - `index.json`, the stills in the order taken and the camera's record for the print (how
//!   many check-ins failed in a row, whether the camera rests), written to a temporary file
//!   and renamed after the files it names.
//!
//! A check-in that fails is tried once more; after [`FAILED_IN_A_ROW`] failed check-ins in a
//! row the camera rests for that print and the record says so. Every id is checked before a
//! path is built from it, no step follows a link, and a still is read back only as the bytes
//! its hash names. Nothing here talks to the camera or sends a picture anywhere; these
//! folders are given to no sandboxed job.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::attachments::{is_sha256, read_capped, write_whole};
use crate::paths::DataDir;
use crate::redraw::{self, Redrawn};
use crate::util::{is_valid_id, now_ms, sha256_hex};

/// The most stills taken on the interval during one print.
pub const MAX_INTERVAL_STILLS: u32 = 60;
/// The most stills a print keeps: the interval's, the first layer's, the last layer's and the
/// end's, with one to spare.
pub const MAX_PER_PRINT: usize = MAX_INTERVAL_STILLS as usize + 4;
/// Failed check-ins in a row after which the camera rests for the print.
pub const FAILED_IN_A_ROW: u32 = 3;
/// The shortest time between two stills on the interval.
const MIN_INTERVAL_MS: i64 = 5 * 60 * 1000;
/// The interval is the print's length divided by this, when that is longer.
const INTERVAL_PARTS: i64 = 40;
const INDEX: &str = "index.json";
const MAX_INDEX_BYTES: u64 = 1024 * 1024;
const MAX_PREVIEW_BYTES: u64 = 4 * 1024 * 1024 + 64 * 1024;

static INDEX_LOCK: Mutex<()> = Mutex::new(());

/// Why a still was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Moment {
    /// The first layer is done.
    FirstLayer,
    /// The interval passed.
    Interval,
    /// The printer reports the last layer.
    LastLayer,
    /// The printer reports the print's end (finished, cancelled or failed).
    End,
}

/// What one report of the followed print says, as the plan reads it.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Seen {
    /// The printer reports that it prints (not preparing, heating or paused).
    pub printing: bool,
    pub layer: Option<u32>,
    pub total_layers: Option<u32>,
    pub remaining_minutes: Option<u32>,
    /// The printer reported the print's end with this report.
    pub ended: bool,
}

/// When the stills of one followed print are taken.
#[derive(Debug, Clone, Default)]
pub(crate) struct StillPlan {
    started_ms: Option<i64>,
    last_ms: Option<i64>,
    intervals: u32,
    first_layer: bool,
    last_layer: bool,
    end: bool,
}

impl StillPlan {
    /// The still this report asks for at `now_ms`, if any; it counts as taken.
    pub(crate) fn due(&mut self, seen: Seen, now_ms: i64) -> Option<Moment> {
        if self.end {
            return None;
        }
        if seen.ended {
            self.end = true;
            return Some(Moment::End);
        }
        if !seen.printing {
            return None;
        }
        let started = *self.started_ms.get_or_insert(now_ms);
        let layer = seen.layer.unwrap_or(0);
        if !self.first_layer && layer >= 2 {
            self.first_layer = true;
            self.last_ms = Some(now_ms);
            return Some(Moment::FirstLayer);
        }
        if !self.last_layer
            && let Some(total) = seen.total_layers
            && total >= 2
            && layer >= total
        {
            self.last_layer = true;
            self.last_ms = Some(now_ms);
            return Some(Moment::LastLayer);
        }
        if !self.first_layer || self.last_layer || self.intervals >= MAX_INTERVAL_STILLS {
            return None;
        }
        let elapsed = now_ms.saturating_sub(started);
        let left = i64::from(seen.remaining_minutes.unwrap_or(0)) * 60 * 1000;
        let interval = MIN_INTERVAL_MS.max(elapsed.saturating_add(left) / INTERVAL_PARTS);
        let last = self.last_ms.unwrap_or(started);
        if now_ms.saturating_sub(last) < interval {
            return None;
        }
        self.intervals += 1;
        self.last_ms = Some(now_ms);
        Some(Moment::Interval)
    }
}

/// A still as the index keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StillEntry {
    /// SHA-256 of the normal form; also its file name and the still's id.
    pub sha256: String,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub preview_width: u32,
    pub preview_height: u32,
    pub moment: Moment,
    pub layer: Option<u32>,
    pub total_layers: Option<u32>,
    pub taken_at_ms: i64,
    /// The AI check's look at this still, when it had one ([`crate::camera_check`]).
    #[serde(default)]
    pub check: Option<crate::camera_check::CheckRecord>,
}

/// The camera's record of one print, its `index.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Record {
    #[serde(default)]
    stills: Vec<StillEntry>,
    /// How many looks of the AI check the print had.
    #[serde(default)]
    looks: u32,
    #[serde(default)]
    failed_in_a_row: u32,
    #[serde(default)]
    rested: bool,
}

/// A still of a print, as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraStill {
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub moment: Moment,
    pub layer: Option<u32>,
    pub total_layers: Option<u32>,
    pub taken_at_ms: i64,
    /// The preview, a PNG, in base64.
    pub preview_png_base64: String,
    /// The AI check's look at this still, when it had one.
    pub look: Option<Look>,
}

/// A look of the AI check, as the window shows it: the model's reading is its words, shown
/// in quotes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Look {
    /// `ok`, `refused`, `cut`, `unreadable` or `provider_error`.
    pub outcome: String,
    pub reading: Option<crate::camera_check::Reading>,
    pub model: String,
    /// How many earlier stills the end's overview held; 0 for any other look.
    pub overview_stills: u32,
    pub at_ms: i64,
}

impl Look {
    /// The look as the window shows it, of the record kept with the still.
    pub fn of(check: crate::camera_check::CheckRecord) -> Self {
        Self {
            outcome: check.outcome,
            reading: check.reading,
            model: check.model,
            overview_stills: check.overview_stills,
            at_ms: check.at_ms,
        }
    }
}

/// The camera's stills of one print, oldest first, and whether the camera rests for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintCameraPictures {
    pub job_id: String,
    pub stills: Vec<CameraStill>,
    /// The camera rests for this print: [`FAILED_IN_A_ROW`] check-ins failed in a row.
    pub rested: bool,
}

/// Where a still was asked for: the print and the moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StillRequest {
    pub job_id: String,
    pub moment: Moment,
    pub layer: Option<u32>,
    pub total_layers: Option<u32>,
}

/// The follower's end of the camera's queue.
pub(crate) type StillSender = tokio::sync::mpsc::UnboundedSender<StillRequest>;

/// Why stills were not kept, listed, read or removed.
#[derive(Debug, thiserror::Error)]
pub enum StillError {
    /// Said to the person as it is.
    #[error("{0}")]
    Invalid(String),
    #[error("the camera's pictures of this print could not be kept: {0}")]
    Io(#[from] std::io::Error),
}

fn invalid(message: &str) -> StillError {
    StillError::Invalid(message.to_owned())
}

/// The folder of a print's stills, after checking the id and that no folder on the way that
/// exists is a link.
fn folder(data: &DataDir, job_id: &str) -> Result<PathBuf, StillError> {
    if !is_valid_id(job_id) {
        return Err(invalid("a print job id is a Hotend id; this one is not"));
    }
    let mut dir = data.root().join("camera");
    for next in [None, Some(job_id)] {
        if let Some(part) = next {
            dir.push(part);
        }
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if !meta.is_dir() => {
                return Err(invalid("the camera folder is not as Hotend left it"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(dir)
}

fn picture_file(sha256: &str) -> String {
    format!("{sha256}.jpg")
}

fn preview_file(sha256: &str) -> String {
    format!("{sha256}.preview.png")
}

fn read_record(dir: &Path) -> Result<Record, StillError> {
    match read_capped(&dir.join(INDEX), MAX_INDEX_BYTES) {
        Ok(bytes) => {
            let mut record: Record = serde_json::from_slice(&bytes)
                .map_err(|_| invalid("the list of this print's camera pictures is damaged"))?;
            record.stills.retain(|e| is_sha256(&e.sha256));
            Ok(record)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Record::default()),
        Err(_) => Err(invalid(
            "the list of this print's camera pictures is damaged",
        )),
    }
}

fn write_record(dir: &Path, record: &Record) -> Result<(), StillError> {
    std::fs::create_dir_all(dir)?;
    let text = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
    write_whole(&dir.join(INDEX), &text)?;
    Ok(())
}

/// Removes from a print's folder every entry the index does not name (files left by a crash
/// and partial files); a link is removed itself, a folder left alone.
fn sweep(dir: &Path, record: &Record) -> Result<(), StillError> {
    let mut named: std::collections::BTreeSet<String> = std::iter::once(INDEX.to_owned()).collect();
    for entry in &record.stills {
        named.insert(picture_file(&entry.sha256));
        named.insert(preview_file(&entry.sha256));
    }
    let listing = match std::fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for item in listing {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        if named.contains(&name) || item.file_type()?.is_dir() {
            continue;
        }
        remove_quietly(&dir.join(item.file_name()))?;
    }
    Ok(())
}

fn remove_quietly(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Keeps a still of a print: its normal form and its preview. The same still twice is kept
/// once; past [`MAX_PER_PRINT`] it is refused. A kept still ends a run of failed check-ins.
/// Returns whether it is new.
pub(crate) fn keep(
    data: &DataDir,
    request: &StillRequest,
    drawn: &Redrawn,
) -> Result<bool, StillError> {
    let dir = folder(data, &request.job_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut record = read_record(&dir)?;
    sweep(&dir, &record)?;
    record.failed_in_a_row = 0;
    if record
        .stills
        .iter()
        .any(|e| e.sha256 == drawn.normal.sha256)
    {
        write_record(&dir, &record)?;
        return Ok(false);
    }
    if record.stills.len() >= MAX_PER_PRINT {
        return Err(invalid("This print keeps no more camera pictures."));
    }
    std::fs::create_dir_all(&dir)?;
    // The files first, the index last: a crash in between leaves files no index names.
    write_whole(
        &dir.join(picture_file(&drawn.normal.sha256)),
        &drawn.normal.bytes,
    )?;
    write_whole(
        &dir.join(preview_file(&drawn.normal.sha256)),
        &drawn.preview.bytes,
    )?;
    record.stills.push(StillEntry {
        sha256: drawn.normal.sha256.clone(),
        bytes: drawn.normal.bytes.len() as u64,
        width: drawn.normal.width,
        height: drawn.normal.height,
        preview_width: drawn.preview.width,
        preview_height: drawn.preview.height,
        moment: request.moment,
        layer: request.layer,
        total_layers: request.total_layers,
        taken_at_ms: now_ms(),
        check: None,
    });
    write_record(&dir, &record)?;
    Ok(true)
}

/// Keeps a look of the AI check with its still and counts it for the print. A still the
/// print no longer keeps (its pictures were deleted meanwhile) keeps nothing, and the look is
/// not counted.
pub(crate) fn record_look(
    data: &DataDir,
    job_id: &str,
    sha256: &str,
    look: crate::camera_check::CheckRecord,
) -> Result<bool, StillError> {
    let dir = folder(data, job_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut record = read_record(&dir)?;
    let Some(entry) = record.stills.iter_mut().find(|e| e.sha256 == sha256) else {
        return Ok(false);
    };
    entry.check = Some(look);
    record.looks = record.looks.saturating_add(1);
    write_record(&dir, &record)?;
    Ok(true)
}

/// How many looks of the AI check a print had.
pub(crate) fn looks(data: &DataDir, job_id: &str) -> Result<u32, StillError> {
    let dir = folder(data, job_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    Ok(read_record(&dir)?.looks)
}

/// Counts a failed check-in of a print; returns whether the camera rests for it from now on
/// (the failure that made it rest returns true, and so does every one after).
pub(crate) fn failed(data: &DataDir, job_id: &str) -> Result<bool, StillError> {
    let dir = folder(data, job_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut record = read_record(&dir)?;
    record.failed_in_a_row = record.failed_in_a_row.saturating_add(1);
    if record.failed_in_a_row >= FAILED_IN_A_ROW {
        record.rested = true;
    }
    write_record(&dir, &record)?;
    Ok(record.rested)
}

/// Whether the camera rests for a print.
pub(crate) fn resting(data: &DataDir, job_id: &str) -> Result<bool, StillError> {
    let dir = folder(data, job_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    Ok(read_record(&dir)?.rested)
}

/// The stills of a print, oldest first, with their previews. One whose preview is gone, too
/// large or not the PNG the index describes is left out, not shown broken.
pub fn list(data: &DataDir, job_id: &str) -> Result<PrintCameraPictures, StillError> {
    let dir = folder(data, job_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let record = read_record(&dir)?;
    let mut stills = Vec::new();
    for entry in record.stills {
        let Ok(preview) = read_capped(&dir.join(preview_file(&entry.sha256)), MAX_PREVIEW_BYTES)
        else {
            continue;
        };
        if redraw::png_size(&preview) != Some((entry.preview_width, entry.preview_height)) {
            continue;
        }
        stills.push(CameraStill {
            sha256: entry.sha256,
            width: entry.width,
            height: entry.height,
            moment: entry.moment,
            layer: entry.layer,
            total_layers: entry.total_layers,
            taken_at_ms: entry.taken_at_ms,
            preview_png_base64: base64::engine::general_purpose::STANDARD.encode(preview),
            look: entry.check.map(Look::of),
        });
    }
    Ok(PrintCameraPictures {
        job_id: job_id.to_owned(),
        stills,
        rested: record.rested,
    })
}

/// The kept entries of a print, oldest first, without reading their files.
pub fn entries(data: &DataDir, job_id: &str) -> Result<Vec<StillEntry>, StillError> {
    let dir = folder(data, job_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    Ok(read_record(&dir)?.stills)
}

/// A still's normal form, read and checked: `None` when the print keeps none by that hash or
/// its file is gone, a link, too large, no longer the bytes its hash names, or not a JPEG of
/// its pixels alone at the size the index gives.
pub fn normal_form(
    data: &DataDir,
    job_id: &str,
    sha256: &str,
) -> Result<Option<redraw::Drawn>, StillError> {
    if !is_sha256(sha256) {
        return Err(invalid("a picture is named by a SHA-256; this is not one"));
    }
    let dir = folder(data, job_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = read_record(&dir)?
        .stills
        .into_iter()
        .find(|e| e.sha256 == sha256)
    else {
        return Ok(None);
    };
    let Ok(bytes) = read_capped(&dir.join(picture_file(sha256)), redraw::MAX_FINE_BYTES) else {
        return Ok(None);
    };
    let size = (entry.width, entry.height);
    Ok(
        (sha256_hex(&bytes) == sha256 && redraw::jpeg_frame(&bytes) == Ok(size)).then(|| {
            redraw::Drawn {
                sha256: sha256.to_owned(),
                bytes,
                width: size.0,
                height: size.1,
            }
        }),
    )
}

/// Removes every still of a print and its record: the index first, then the files (a link:
/// the link only), then the folder when it is empty. Returns how many stills it named.
pub fn remove_all(data: &DataDir, job_id: &str) -> Result<usize, StillError> {
    let dir = folder(data, job_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let record = match read_record(&dir) {
        Ok(record) => record,
        // A damaged index names nothing; the sweep below removes what is there.
        Err(StillError::Invalid(_)) => Record::default(),
        Err(error) => return Err(error),
    };
    remove_quietly(&dir.join(INDEX))?;
    sweep(&dir, &Record::default())?;
    // Gone already, or a folder someone put inside keeps it: either way nothing to do.
    let _ = std::fs::remove_dir(&dir);
    Ok(record.stills.len())
}

/// Removes the stills and records of every print job named, for a delete of what they
/// belong to (a project's delete must call this with its jobs: camera pictures may show the
/// room around the printer and must not outlive their print). A name that is not a Hotend
/// id is refused before anything is removed. Returns how many stills the records named.
pub fn remove_for_jobs(data: &DataDir, job_ids: &[String]) -> Result<usize, StillError> {
    if job_ids.iter().any(|id| !is_valid_id(id)) {
        return Err(invalid("a print job id is a Hotend id; this one is not"));
    }
    let mut removed = 0;
    for job_id in job_ids {
        removed += remove_all(data, job_id)?;
    }
    Ok(removed)
}

#[cfg(test)]
#[path = "camera_stills_tests.rs"]
mod tests;
