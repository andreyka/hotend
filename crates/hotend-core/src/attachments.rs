//! Pictures a person attaches to a chat message, kept on this computer with the chat.
//!
//! A person picks a file in the window's own dialog; it is drawn again in the sandbox
//! ([`crate::redraw`]) and only what the engine wrote is kept, under
//! `<data>/attachments/<project id>/<chat id>/`:
//! - `<sha256>.jpg`, the normal sent form, named by its SHA-256, which is also the
//!   attachment's id;
//! - `<fine sha256>.jpg`, the fine sent form;
//! - `<sha256>.preview.png`, the preview the window shows;
//! - `index.json`, which describes them (hashes, sizes, the kind, the hash of the picked file,
//!   the cleaned name, when). It is written to a temporary file and renamed; the files it
//!   names are written before it, so a crash leaves at most files no index names.
//!
//! Whether an attachment was sent is what the core itself recorded when it sent it: at
//! `message_send` the core writes each send (the run, the form, when) into the index, which
//! only the core writes ([`mark_sent`]). The conversation the agent hands back only places a
//! picture in it and never tells that one was sent. Every form is checked against its hash
//! when it is read to be sent.
//! The picked file's name is untrusted and kept only cleaned to one plain line
//! ([`crate::research::plain`]); it is never audited.
//!
//! Every id is checked before a path is built from it, a hash argument is 64 lowercase hex
//! characters and is looked up in the index, and no step follows a link: a folder on the way
//! that is a link is refused, and removing a file that is a link removes the link only.
//! These folders are not given to any sandboxed job; a picked file reaches the engine as a
//! copy in its job folder.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::paths::DataDir;
use crate::redraw::{self, Redrawn};
use crate::util::{is_valid_id, now_ms, sha256_hex};

/// The sides the sent forms are drawn at. The normal form fits the standard image size of
/// Anthropic's models, 1,568 pixels on the long edge; the fine form fits the high-resolution
/// size its documentation gives for Claude 4.7 and later models, 2,576 pixels; both from
/// <https://platform.claude.com/docs/en/build-with-claude/vision> (read 2026-12-07). Which
/// form a model is sent is decided where the message is sent.
pub const SIDES: redraw::Sides = redraw::Sides {
    side: 1568,
    fine_side: 2576,
    preview_side: PREVIEW_SIDE,
};

/// The most attachments a chat holds that are waiting to be sent.
pub const MAX_PENDING: usize = 4;
/// The most characters of the cleaned file name kept.
pub const NAME_CHARS: usize = 80;
/// The longest side of a preview, in pixels.
pub const PREVIEW_SIDE: u32 = 384;
const INDEX: &str = "index.json";
/// The largest index read: four entries are a few kilobytes.
const MAX_INDEX_BYTES: u64 = 1024 * 1024;
/// The largest preview read back for the window.
pub(crate) const MAX_PREVIEW_BYTES: u64 = 4 * 1024 * 1024 + 64 * 1024;
/// The largest sent form read back: a fine form at its cap.
pub const MAX_FORM_BYTES: u64 = redraw::MAX_FINE_BYTES;

/// One read-modify-write of an index at a time.
static INDEX_LOCK: Mutex<()> = Mutex::new(());

/// What an attachment is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    /// A picture the person picked.
    Picture,
}

/// Which sent form goes with a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    /// The normal form.
    #[default]
    Normal,
    /// The fine form, for a model whose provider documents the larger size.
    Fine,
}

/// One send of an attachment, as the core recorded it when it sent the message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    /// The run of the message it went with.
    pub run_id: String,
    pub detail: Detail,
    /// SHA-256 of the form that went.
    pub form_sha256: String,
    pub at_ms: i64,
    /// Only a send covered by the review dialog can supply a reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_provider: Option<crate::egress::ProviderKind>,
}

fn waiting_by_default() -> bool {
    true
}

/// An attachment as the index describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentEntry {
    /// SHA-256 of the normal form; also its file name and the attachment's id.
    pub sha256: String,
    /// SHA-256 of the fine form; also its file name.
    pub fine_sha256: String,
    pub kind: AttachmentKind,
    /// SHA-256 of the picked file, which is not kept.
    pub source_sha256: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub fine_width: u32,
    pub fine_height: u32,
    pub fine_bytes: u64,
    pub preview_width: u32,
    pub preview_height: u32,
    /// The picked file's name, cleaned to one plain line; may be empty.
    pub name: String,
    /// The format the picked file was read as.
    pub source_format: String,
    /// Whether the picked file was animated; only its first picture was kept.
    pub animated: bool,
    /// The form a message takes unless the person chooses the other.
    pub detail: Detail,
    pub added_at_ms: i64,
    /// Whether it waits for the next message. A sent picture taken again waits again.
    #[serde(default = "waiting_by_default")]
    pub waiting: bool,
    /// Every time the core sent it, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sent: Vec<Sent>,
}

impl AttachmentEntry {
    /// The SHA-256 of one form.
    pub fn form_sha256(&self, detail: Detail) -> &str {
        match detail {
            Detail::Normal => &self.sha256,
            Detail::Fine => &self.fine_sha256,
        }
    }
}

/// An attachment as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub sha256: String,
    pub kind: AttachmentKind,
    pub width: u32,
    pub height: u32,
    pub fine_width: u32,
    pub fine_height: u32,
    /// The picked file's name, cleaned to one plain line (data; may be empty).
    pub name: String,
    pub animated: bool,
    pub detail: Detail,
    pub added_at_ms: i64,
    /// Whether it waits for the next message.
    pub waiting: bool,
    /// Whether the core has sent it with a message of this chat.
    pub sent: bool,
    /// The preview, a PNG, in base64.
    pub preview_png_base64: String,
}

/// Why an attachment was not kept, listed or removed.
#[derive(Debug, thiserror::Error)]
pub enum AttachmentError {
    /// Said to the person as it is.
    #[error("{0}")]
    Invalid(String),
    #[error("the attachments of this chat could not be kept: {0}")]
    Io(#[from] std::io::Error),
}

fn invalid(message: &str) -> AttachmentError {
    AttachmentError::Invalid(message.to_owned())
}

/// Whether `text` is a SHA-256 as Hotend writes it: 64 lowercase hex characters.
pub fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The folder of a chat's attachments, after checking both ids and that no folder on the way
/// that exists is a link.
fn folder(data: &DataDir, project_id: &str, chat_id: &str) -> Result<PathBuf, AttachmentError> {
    if !is_valid_id(project_id) || !is_valid_id(chat_id) {
        return Err(invalid(
            "a project or chat id is a Hotend id; this one is not",
        ));
    }
    let mut dir = data.root().join("attachments");
    for next in [None, Some(project_id), Some(chat_id)] {
        if let Some(part) = next {
            dir.push(part);
        }
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if !meta.is_dir() => {
                return Err(invalid("the attachments folder is not as Hotend left it"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(dir)
}

/// Reads a file under a cap, refusing a link.
pub(crate) fn read_capped(path: &Path, cap: u64) -> std::io::Result<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(std::io::Error::other("not a plain file"));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(cap + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(std::io::Error::other("too large"));
    }
    Ok(bytes)
}

/// Writes a file through a temporary file and a rename, so it is whole or absent.
pub(crate) fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("no file name"))?
        .to_string_lossy()
        .into_owned();
    let partial = path.with_file_name(format!(".{name}.partial"));
    match std::fs::remove_file(&partial) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&partial, path)
}

fn read_index(dir: &Path) -> Result<Vec<AttachmentEntry>, AttachmentError> {
    match read_capped(&dir.join(INDEX), MAX_INDEX_BYTES) {
        Ok(bytes) => {
            let entries: Vec<AttachmentEntry> = serde_json::from_slice(&bytes)
                .map_err(|_| invalid("the list of this chat's attachments is damaged"))?;
            Ok(entries
                .into_iter()
                .filter(|e| is_sha256(&e.sha256) && is_sha256(&e.fine_sha256))
                .collect())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err(invalid("the list of this chat's attachments is damaged")),
    }
}

fn write_index(dir: &Path, entries: &[AttachmentEntry]) -> Result<(), AttachmentError> {
    let text = serde_json::to_vec_pretty(entries).map_err(std::io::Error::other)?;
    write_whole(&dir.join(INDEX), &text)?;
    Ok(())
}

/// Removes from a chat's folder every entry the index does not name: files left by a crash
/// between the files and the index (of a picture being kept or removed) and partial files. A
/// link is removed itself, never its target; a folder is left alone; nothing outside the
/// chat's folder is touched.
fn sweep(dir: &Path, entries: &[AttachmentEntry]) -> Result<(), AttachmentError> {
    let mut named: std::collections::BTreeSet<String> = std::iter::once(INDEX.to_owned()).collect();
    for entry in entries {
        named.insert(form_file(&entry.sha256));
        named.insert(form_file(&entry.fine_sha256));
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
        if named.contains(&name) {
            continue;
        }
        // The entry's own type, not followed: a link reads as a link.
        if item.file_type()?.is_dir() {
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

fn form_file(sha256: &str) -> String {
    format!("{sha256}.jpg")
}

fn preview_file(sha256: &str) -> String {
    format!("{sha256}.preview.png")
}

/// The picked file, read whole, refused past [`redraw::MAX_PICKED_BYTES`].
pub fn read_picked(path: &Path) -> Result<Vec<u8>, AttachmentError> {
    let not_found = || invalid("That file could not be opened: choose another one.");
    let too_large = || invalid("That file is too large: choose a picture of at most 64 MB.");
    let metadata = std::fs::metadata(path).map_err(|_| not_found())?;
    if !metadata.is_file() {
        return Err(not_found());
    }
    if metadata.len() > redraw::MAX_PICKED_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| not_found())?
        .take(redraw::MAX_PICKED_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| not_found())?;
    if bytes.len() as u64 > redraw::MAX_PICKED_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// The cleaned one-line form of a picked file's name: its last part, plain, short.
pub fn clean_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    // `plain` marks a cut with one more character, an ellipsis.
    crate::research::plain(&name, NAME_CHARS - 1)
}

/// How many attachments of the chat wait for the next message; sent ones do not count.
pub fn waiting_count(
    data: &DataDir,
    project_id: &str,
    chat_id: &str,
) -> Result<usize, AttachmentError> {
    let dir = folder(data, project_id, chat_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    Ok(read_index(&dir)?.iter().filter(|e| e.waiting).count())
}

fn full() -> AttachmentError {
    invalid("A message takes at most four pictures: remove one before adding another.")
}

/// Keeps a picture drawn again with a chat. The same picture twice is kept once; a picture
/// the chat already sent waits again; past [`MAX_PENDING`] waiting it is refused. Returns the
/// entry kept (or already there) and whether it now waits where it did not.
pub fn keep(
    data: &DataDir,
    project_id: &str,
    chat_id: &str,
    drawn: Redrawn,
    source_sha256: String,
    name: String,
) -> Result<(AttachmentEntry, bool), AttachmentError> {
    let dir = folder(data, project_id, chat_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = read_index(&dir)?;
    sweep(&dir, &entries)?;
    let waiting = entries.iter().filter(|e| e.waiting).count();
    if let Some(at) = entries.iter().position(|e| e.sha256 == drawn.normal.sha256) {
        if entries[at].waiting {
            return Ok((entries[at].clone(), false));
        }
        if waiting >= MAX_PENDING {
            return Err(full());
        }
        // Sent with an earlier message and taken again: the kept forms go again.
        entries[at].waiting = true;
        write_index(&dir, &entries)?;
        return Ok((entries[at].clone(), true));
    }
    if waiting >= MAX_PENDING {
        return Err(full());
    }
    std::fs::create_dir_all(&dir)?;
    // The files first, the index last: a crash in between leaves files no index names.
    write_whole(
        &dir.join(form_file(&drawn.normal.sha256)),
        &drawn.normal.bytes,
    )?;
    write_whole(&dir.join(form_file(&drawn.fine.sha256)), &drawn.fine.bytes)?;
    write_whole(
        &dir.join(preview_file(&drawn.normal.sha256)),
        &drawn.preview.bytes,
    )?;
    let entry = AttachmentEntry {
        sha256: drawn.normal.sha256.clone(),
        fine_sha256: drawn.fine.sha256.clone(),
        kind: AttachmentKind::Picture,
        source_sha256,
        width: drawn.normal.width,
        height: drawn.normal.height,
        bytes: drawn.normal.bytes.len() as u64,
        fine_width: drawn.fine.width,
        fine_height: drawn.fine.height,
        fine_bytes: drawn.fine.bytes.len() as u64,
        preview_width: drawn.preview.width,
        preview_height: drawn.preview.height,
        name,
        source_format: drawn.source_format,
        animated: drawn.animated,
        detail: Detail::Normal,
        added_at_ms: now_ms(),
        waiting: true,
        sent: Vec::new(),
    };
    entries.push(entry.clone());
    write_index(&dir, &entries)?;
    Ok((entry, true))
}

/// The attachments of a chat, oldest first, with their previews. One whose preview is gone,
/// too large or not the PNG the index describes is left out, not shown broken.
pub fn list(
    data: &DataDir,
    project_id: &str,
    chat_id: &str,
) -> Result<Vec<Attachment>, AttachmentError> {
    let dir = folder(data, project_id, chat_id)?;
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
        shown.push(Attachment {
            sha256: entry.sha256,
            kind: entry.kind,
            width: entry.width,
            height: entry.height,
            fine_width: entry.fine_width,
            fine_height: entry.fine_height,
            name: entry.name,
            animated: entry.animated,
            detail: entry.detail,
            added_at_ms: entry.added_at_ms,
            waiting: entry.waiting,
            sent: !entry.sent.is_empty(),
            preview_png_base64: base64::engine::general_purpose::STANDARD.encode(preview),
        });
    }
    Ok(shown)
}

/// The index entry of one attachment of a chat; `None` when the chat holds none by that hash.
pub fn entry(
    data: &DataDir,
    project_id: &str,
    chat_id: &str,
    sha256: &str,
) -> Result<Option<AttachmentEntry>, AttachmentError> {
    if !is_sha256(sha256) {
        return Err(invalid(
            "an attachment is named by a SHA-256; this is not one",
        ));
    }
    let dir = folder(data, project_id, chat_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    Ok(read_index(&dir)?.into_iter().find(|e| e.sha256 == sha256))
}

/// One sent form of an attachment, read and checked against its hash and its shape: `None`
/// when the file is gone, a link, too large, no longer the bytes the hash names, or not a
/// JPEG of its pixels alone at the size the index gives ([`redraw::jpeg_frame`]). What goes
/// out is then always a file of that shape, whatever is in the folder.
pub fn read_form(
    data: &DataDir,
    project_id: &str,
    chat_id: &str,
    entry: &AttachmentEntry,
    detail: Detail,
) -> Result<Option<Vec<u8>>, AttachmentError> {
    let sha256 = entry.form_sha256(detail);
    if !is_sha256(sha256) {
        return Ok(None);
    }
    let size = match detail {
        Detail::Normal => (entry.width, entry.height),
        Detail::Fine => (entry.fine_width, entry.fine_height),
    };
    let dir = folder(data, project_id, chat_id)?;
    match read_capped(&dir.join(form_file(sha256)), MAX_FORM_BYTES) {
        Ok(bytes) if sha256_hex(&bytes) == sha256 && redraw::jpeg_frame(&bytes) == Ok(size) => {
            Ok(Some(bytes))
        }
        Ok(_) | Err(_) => Ok(None),
    }
}

/// Every attachment of a chat as the index describes it, oldest first.
pub fn entries(
    data: &DataDir,
    project_id: &str,
    chat_id: &str,
) -> Result<Vec<AttachmentEntry>, AttachmentError> {
    let dir = folder(data, project_id, chat_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    read_index(&dir)
}

/// Records that the core sent these attachments (each with the form named) with the message
/// of run `run_id`: each must be waiting; it stops waiting and the send is written to the
/// index. All or nothing: one that does not wait refuses them all and nothing is written.
/// Only `message_send` calls this, before the run can make its first request: a picture
/// never goes out without its record.
pub fn mark_sent(
    data: &DataDir,
    project_id: &str,
    chat_id: &str,
    run_id: &str,
    sends: &[(String, Detail)],
) -> Result<(), AttachmentError> {
    mark_sent_for(data, project_id, chat_id, run_id, sends, None)
}

/// Bind the send to the agreed provider when the dialog also covered
/// reviews. A later provider change or a chat marker cannot grant access.
pub(crate) fn mark_sent_for(
    data: &DataDir,
    project_id: &str,
    chat_id: &str,
    run_id: &str,
    sends: &[(String, Detail)],
    review_provider: Option<crate::egress::ProviderKind>,
) -> Result<(), AttachmentError> {
    let dir = folder(data, project_id, chat_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = read_index(&dir)?;
    let at_ms = now_ms();
    for (sha256, detail) in sends {
        let Some(entry) = entries
            .iter_mut()
            .find(|e| &e.sha256 == sha256 && e.waiting)
        else {
            return Err(invalid(
                "That picture no longer waits to be sent with this chat: add it again.",
            ));
        };
        let form_sha256 = entry.form_sha256(*detail).to_owned();
        entry.waiting = false;
        entry.sent.push(Sent {
            run_id: run_id.to_owned(),
            detail: *detail,
            form_sha256,
            at_ms,
            review_provider,
        });
    }
    write_index(&dir, &entries)
}

/// The SHA-256 of every kept picture a run of a project must not send unless the core put it
/// in: each kept form of every chat of the project by its name and each preview by its bytes,
/// and every picture and preview kept with any report ([`crate::pictures::all_known`]). Read
/// from the files themselves, not the index, so a damaged index or a file no index names
/// still counts. A folder or file that is a link is not followed.
pub fn project_known(
    data: &DataDir,
    project_id: &str,
) -> Result<std::collections::BTreeSet<String>, AttachmentError> {
    if !is_valid_id(project_id) {
        return Err(invalid("a project id is a Hotend id; this one is not"));
    }
    let mut known = chats_known(data, project_id)?;
    known.extend(
        crate::pictures::all_known(data).map_err(|error| match error {
            crate::pictures::PictureError::Invalid(message) => AttachmentError::Invalid(message),
            crate::pictures::PictureError::Io(error) => AttachmentError::Io(error),
        })?,
    );
    Ok(known)
}

/// The kept forms and previews of every chat of a project, as [`project_known`] reads them.
fn chats_known(
    data: &DataDir,
    project_id: &str,
) -> Result<std::collections::BTreeSet<String>, AttachmentError> {
    let mut known = std::collections::BTreeSet::new();
    let root = data.root().join("attachments").join(project_id);
    for dir in [data.root().join("attachments"), root.clone()] {
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if !meta.is_dir() => {
                return Err(invalid("the attachments folder is not as Hotend left it"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(known),
            Err(error) => return Err(error.into()),
        }
    }
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for chat in std::fs::read_dir(&root)? {
        let chat = chat?;
        let name = chat.file_name().to_string_lossy().into_owned();
        if !is_valid_id(&name) || !chat.file_type()?.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(chat.path())? {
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

/// Removes an attachment of a chat: its line of the index first, then its files (a file that
/// is a link: the link only). A picture the core sent stays with the chat, which shows it in
/// its conversation: if it waits again it only stops waiting, and otherwise it is refused.
/// Returns the entry removed or taken off the next message.
pub fn remove(
    data: &DataDir,
    project_id: &str,
    chat_id: &str,
    sha256: &str,
) -> Result<AttachmentEntry, AttachmentError> {
    if !is_sha256(sha256) {
        return Err(invalid(
            "an attachment is named by a SHA-256; this is not one",
        ));
    }
    let dir = folder(data, project_id, chat_id)?;
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries = read_index(&dir)?;
    let Some(at) = entries.iter().position(|e| e.sha256 == sha256) else {
        return Err(invalid("That attachment is not with this chat."));
    };
    if !entries[at].sent.is_empty() {
        if !entries[at].waiting {
            return Err(invalid(
                "That picture was sent with a message and stays with the chat.",
            ));
        }
        entries[at].waiting = false;
        write_index(&dir, &entries)?;
        return Ok(entries[at].clone());
    }
    let entry = entries.remove(at);
    write_index(&dir, &entries)?;
    for file in [
        form_file(&entry.sha256),
        form_file(&entry.fine_sha256),
        preview_file(&entry.sha256),
    ] {
        match std::fs::remove_file(dir.join(file)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(entry)
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
pub(crate) mod tests;
