//! A person's own pictures of a print, kept with their report of it.
//!
//! A person picks them in the window's own file dialog, at most [`MAX_PER_REPORT`] per
//! report. Nothing of the picked file is kept as it is: it is drawn again in the sandbox
//! ([`crate::redraw`], the same drawing as a chat attachment's) and only what the engine
//! wrote is kept, under `<data>/pictures/<report id>/`:
//! - `<sha256>.jpg`, the picture at the fine size (2,576 pixels on the long edge at most),
//!   named by its SHA-256, which is also the picture's id;
//! - `<sha256>.preview.png`, the preview the window shows;
//! - `index.json`, which describes them, written to a temporary file and renamed after the
//!   files it names.
//!
//! The picked file's name is untrusted and kept only cleaned to one plain line. Nothing here
//! sends a picture anywhere and the pictures do not reach the assistant: a person may use one
//! in a chat, and then the core draws it again as that chat's own attachment
//! ([`crate::attachments`]), never handing the assistant this file. Every id is checked
//! before a path is built from it, no step follows a link, and a picture is read back only as
//! the bytes its hash names, a JPEG of its pixels alone at the size the index gives. These
//! folders are given to no sandboxed job.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::attachments::{is_sha256, read_capped, write_whole};
use crate::paths::DataDir;
use crate::redraw::{self, Redrawn};
use crate::util::{is_valid_id, now_ms, sha256_hex};

/// The most pictures a report keeps.
pub const MAX_PER_REPORT: usize = 3;
const INDEX: &str = "index.json";
const MAX_INDEX_BYTES: u64 = 1024 * 1024;
const MAX_PREVIEW_BYTES: u64 = 4 * 1024 * 1024 + 64 * 1024;
/// The largest kept picture read back: the fine form at its cap.
pub const MAX_PICTURE_BYTES: u64 = redraw::MAX_FINE_BYTES;

static INDEX_LOCK: Mutex<()> = Mutex::new(());

/// A picture as the index keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PictureEntry {
    /// SHA-256 of the kept JPEG; also its file name and the picture's id.
    pub sha256: String,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub preview_width: u32,
    pub preview_height: u32,
    /// SHA-256 of the picked file, which is not kept.
    pub source_sha256: String,
    /// The picked file's name, cleaned to one plain line; may be empty.
    pub name: String,
    pub source_format: String,
    pub animated: bool,
    pub added_at_ms: i64,
}

/// A person's picture of a print, as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonPicture {
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    /// The picked file's name, cleaned to one plain line (data; may be empty).
    pub name: String,
    pub added_at_ms: i64,
    /// The preview, a PNG, in base64.
    pub preview_png_base64: String,
}

/// Why a picture was not kept, listed, read or removed.
#[derive(Debug, thiserror::Error)]
pub enum PictureError {
    /// Said to the person as it is.
    #[error("{0}")]
    Invalid(String),
    #[error("the pictures of this report could not be kept: {0}")]
    Io(#[from] std::io::Error),
}

fn invalid(message: &str) -> PictureError {
    PictureError::Invalid(message.to_owned())
}

/// The folder of a report's pictures, after checking the id and that no folder on the way
/// that exists is a link.
fn folder(data: &DataDir, report_id: &str) -> Result<PathBuf, PictureError> {
    if !is_valid_id(report_id) {
        return Err(invalid("a report id is a Hotend id; this one is not"));
    }
    let mut dir = data.root().join("pictures");
    for next in [None, Some(report_id)] {
        if let Some(part) = next {
            dir.push(part);
        }
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if !meta.is_dir() => {
                return Err(invalid("the pictures folder is not as Hotend left it"));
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

fn read_index(dir: &Path) -> Result<Vec<PictureEntry>, PictureError> {
    match read_capped(&dir.join(INDEX), MAX_INDEX_BYTES) {
        Ok(bytes) => {
            let entries: Vec<PictureEntry> = serde_json::from_slice(&bytes)
                .map_err(|_| invalid("the list of this report's pictures is damaged"))?;
            Ok(entries
                .into_iter()
                .filter(|e| is_sha256(&e.sha256))
                .collect())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err(invalid("the list of this report's pictures is damaged")),
    }
}

fn write_index(dir: &Path, entries: &[PictureEntry]) -> Result<(), PictureError> {
    let text = serde_json::to_vec_pretty(entries).map_err(std::io::Error::other)?;
    write_whole(&dir.join(INDEX), &text)?;
    Ok(())
}

/// Removes from a report's folder every entry the index does not name (files left by a crash
/// and partial files); a link is removed itself, a folder left alone.
fn sweep(dir: &Path, entries: &[PictureEntry]) -> Result<(), PictureError> {
    let mut named: std::collections::BTreeSet<String> = std::iter::once(INDEX.to_owned()).collect();
    for entry in entries {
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
        match std::fs::remove_file(dir.join(item.file_name())) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

/// How many pictures a report keeps.
pub fn count(data: &DataDir, report_id: &str) -> Result<usize, PictureError> {
    let dir = folder(data, report_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    Ok(read_index(&dir)?.len())
}

/// Keeps a picture drawn again with a report: its fine form and its preview. The same
/// picture twice is kept once; a fourth is refused. Returns the entry kept (or already there)
/// and whether it is new.
pub fn keep(
    data: &DataDir,
    report_id: &str,
    drawn: Redrawn,
    source_sha256: String,
    name: String,
) -> Result<(PictureEntry, bool), PictureError> {
    let dir = folder(data, report_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = read_index(&dir)?;
    sweep(&dir, &entries)?;
    if let Some(entry) = entries.iter().find(|e| e.sha256 == drawn.fine.sha256) {
        return Ok((entry.clone(), false));
    }
    if entries.len() >= MAX_PER_REPORT {
        return Err(invalid(
            "A report keeps at most three pictures: remove one before adding another.",
        ));
    }
    std::fs::create_dir_all(&dir)?;
    // The files first, the index last: a crash in between leaves files no index names.
    write_whole(
        &dir.join(picture_file(&drawn.fine.sha256)),
        &drawn.fine.bytes,
    )?;
    write_whole(
        &dir.join(preview_file(&drawn.fine.sha256)),
        &drawn.preview.bytes,
    )?;
    let entry = PictureEntry {
        sha256: drawn.fine.sha256.clone(),
        bytes: drawn.fine.bytes.len() as u64,
        width: drawn.fine.width,
        height: drawn.fine.height,
        preview_width: drawn.preview.width,
        preview_height: drawn.preview.height,
        source_sha256,
        name,
        source_format: drawn.source_format,
        animated: drawn.animated,
        added_at_ms: now_ms(),
    };
    entries.push(entry.clone());
    write_index(&dir, &entries)?;
    Ok((entry, true))
}

/// The pictures of a report, oldest first, with their previews. One whose preview is gone,
/// too large or not the PNG the index describes is left out, not shown broken.
pub fn list(data: &DataDir, report_id: &str) -> Result<Vec<PersonPicture>, PictureError> {
    let dir = folder(data, report_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut shown = Vec::new();
    for entry in read_index(&dir)? {
        let Ok(preview) = read_capped(&dir.join(preview_file(&entry.sha256)), MAX_PREVIEW_BYTES)
        else {
            continue;
        };
        if redraw::png_size(&preview) != Some((entry.preview_width, entry.preview_height)) {
            continue;
        }
        shown.push(PersonPicture {
            sha256: entry.sha256,
            width: entry.width,
            height: entry.height,
            name: entry.name,
            added_at_ms: entry.added_at_ms,
            preview_png_base64: base64::engine::general_purpose::STANDARD.encode(preview),
        });
    }
    Ok(shown)
}

/// One kept picture of a report and its bytes, read and checked: `None` when the report keeps
/// none by that hash, or its file is gone, a link, too large, no longer the bytes the hash
/// names, or not a JPEG of its pixels alone at the size the index gives.
pub fn read(
    data: &DataDir,
    report_id: &str,
    sha256: &str,
) -> Result<Option<(PictureEntry, Vec<u8>)>, PictureError> {
    if !is_sha256(sha256) {
        return Err(invalid("a picture is named by a SHA-256; this is not one"));
    }
    let dir = folder(data, report_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(entry) = read_index(&dir)?.into_iter().find(|e| e.sha256 == sha256) else {
        return Ok(None);
    };
    match read_capped(&dir.join(picture_file(sha256)), MAX_PICTURE_BYTES) {
        Ok(bytes)
            if sha256_hex(&bytes) == sha256
                && redraw::jpeg_frame(&bytes) == Ok((entry.width, entry.height)) =>
        {
            Ok(Some((entry, bytes)))
        }
        Ok(_) | Err(_) => Ok(None),
    }
}

/// Removes a picture of a report: its line of the index first, then its files (a link: the
/// link only). Returns the entry removed.
pub fn remove(data: &DataDir, report_id: &str, sha256: &str) -> Result<PictureEntry, PictureError> {
    if !is_sha256(sha256) {
        return Err(invalid("a picture is named by a SHA-256; this is not one"));
    }
    let dir = folder(data, report_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = read_index(&dir)?;
    let Some(at) = entries.iter().position(|e| e.sha256 == sha256) else {
        return Err(invalid("That picture is not with this report."));
    };
    let entry = entries.remove(at);
    write_index(&dir, &entries)?;
    for file in [picture_file(sha256), preview_file(sha256)] {
        match std::fs::remove_file(dir.join(file)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(entry)
}

/// The SHA-256 of every picture and preview kept with any report: each picture by its name
/// and each preview by its bytes. Read from the files themselves, not the indexes, so a
/// damaged index or a file no index names still counts. A folder or file that is a link is
/// not followed.
pub fn all_known(data: &DataDir) -> Result<std::collections::BTreeSet<String>, PictureError> {
    let mut known = std::collections::BTreeSet::new();
    let root = data.root().join("pictures");
    match std::fs::symlink_metadata(&root) {
        Ok(meta) if !meta.is_dir() => {
            return Err(invalid("the pictures folder is not as Hotend left it"));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(known),
        Err(error) => return Err(error.into()),
    }
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for report in std::fs::read_dir(&root)? {
        let report = report?;
        let name = report.file_name().to_string_lossy().into_owned();
        if !is_valid_id(&name) || !report.file_type()?.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(report.path())? {
            let file = file?;
            if !file.file_type()?.is_file() {
                continue;
            }
            let name = file.file_name().to_string_lossy().into_owned();
            if let Some(sha256) = name.strip_suffix(".jpg").filter(|s| is_sha256(s)) {
                known.insert(sha256.to_owned());
            } else if name.ends_with(".png")
                && let Ok(bytes) = read_capped(&file.path(), MAX_PREVIEW_BYTES)
            {
                known.insert(sha256_hex(&bytes));
            }
        }
    }
    Ok(known)
}

#[cfg(test)]
#[path = "pictures_tests.rs"]
mod tests;
