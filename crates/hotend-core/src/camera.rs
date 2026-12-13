//! The camera's video decoder and the decode of one still.
//!
//! The decoder is Cisco's OpenH264 library, which the person fetches on their own press
//! (`camera_decoder_fetch`): nothing in Hotend's repository, installer or tests carries it.
//! It sits at `<data>/codecs/openh264/` under the one file name pinned here, and before every
//! use its SHA-256 is compared with the one pinned here; a file that differs is not used.
//!
//! A still (the parameter sets and one key picture from `hotend_printer::lan::still`) is
//! decoded by the helper `hotend-decode`, a small program of its own beside the sandbox
//! launcher, run in the sandbox's `decoder` profile. The helper has no network. Its
//! three-task limit counts the helper and, where available, the namespace reaper.
//! Without the reaper one additional task can run before the job reaches the limit.
//! The helper reads its job folder and the library file and writes only to its job
//! folder. The core reads its PNG under a byte cap and checks the header, then hands it to
//! the redraw (`crate::redraw`) as if a person had picked it: the engine draws it again in
//! its own sandbox and the core checks that result as it checks any picked picture. So a
//! camera still leaves through the same redraw and checks as a person's picture.
//!
//! The watch view's pictures take a shorter way, because there are several a second and none is
//! kept or sent: a helper in the same profile, kept for the connection, decodes the stream
//! (`crate::camera_video`), reduces a picture and gives its plain pixels; the core checks the
//! stated size against fixed bounds and the length against the size, and writes the PNG
//! itself. No picture file of the helper's is read, and no engine job runs. When only key
//! pictures can be shown, [`decode_small`] does the same for one of them.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use hotend_sandbox::helpers::DECODER;
use hotend_sandbox::{Policy, Profile};

use crate::paths::DataDir;
use crate::util::sha256_hex;

/// What a picture now says while the camera takes a print's scheduled still.
pub const CAMERA_BUSY: &str = "The camera is taking a picture of the print for Hotend's record; the next one comes in a \
     moment.";
/// The decoder's file name, as Cisco publishes it for Linux x86-64 (release 2.7.0).
pub const OPENH264_FILE: &str = "libopenh264-2.7.0-linux64.8.so";
/// The SHA-256 of that file, unpacked: Cisco's published value for it.
pub const OPENH264_SHA256: &str =
    "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3";
/// The sentence Cisco's licence asks for where the person controls the decoder.
pub const CISCO_NOTICE: &str = "OpenH264 Video Codec provided by Cisco Systems, Inc.";
/// In a debug build, a path that replaces the helper (the tests' stand-in). A release build
/// ignores it.
pub const HELPER_ENV: &str = "HOTEND_DECODE_BIN";
/// The largest still handed to the helper.
pub const MAX_STILL_BYTES: usize = 4 * 1024 * 1024;
/// The largest picture the helper may write back, and the largest side it may have.
pub const MAX_FRAME_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_SIDE: u32 = 4096;
/// How long the core waits for the helper, beyond which the launcher has ended it already.
const WAIT: Duration = Duration::from_secs(20);
/// The largest side of a watch picture, as the helper makes it.
pub const SMALL_SIDE: u32 = 1024;
/// The helper's argument that asks for a watch picture.
const SMALL: &str = "small";

/// The helper's exit codes, a closed list. `hotend-decode` defines the same numbers.
pub mod exit {
    /// A picture was decoded and written as `frame.png`.
    pub const DECODED: i32 = 0;
    /// The input held no whole picture.
    pub const NO_PICTURE: i32 = 10;
    /// The decoder refused the input.
    pub const DECODER_REFUSED: i32 = 11;
    /// The library could not be loaded, or is not one the helper accepts.
    pub const LIBRARY_REFUSED: i32 = 12;
    /// The picture is larger than [`super::MAX_SIDE`] on a side.
    pub const TOO_LARGE: i32 = 13;
    /// The helper was called wrongly, or could not read or write its job folder.
    pub const USAGE: i32 = 2;
}

/// Where the decoder stands on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecoderStatus {
    /// Not fetched yet.
    NotFetched,
    /// Fetched, and its SHA-256 is the pinned one.
    Ready,
    /// A file is there whose SHA-256 is not the pinned one: it is not used.
    Differs,
    /// No decoder is pinned for this system yet (only Linux x86-64 is).
    NotAvailable,
}

/// What the window shows about the decoder.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CameraDecoder {
    pub status: DecoderStatus,
    /// The file Hotend fetches and uses.
    pub file: String,
    /// [`CISCO_NOTICE`].
    pub notice: String,
    /// Whether the decode helper sits beside the application.
    pub helper_found: bool,
    /// What one look of the AI check costs with the model chosen now
    /// ([`crate::camera_check::cost_sentence`]); none without a chosen model that takes
    /// pictures.
    pub look_cost: Option<String>,
    /// Cisco's licence as fetched beside the decoder
    /// ([`crate::camera_fetch::licence_text`]); none while it is not fetched.
    pub licence: Option<String>,
}

impl CameraDecoder {
    pub fn of(data: &DataDir) -> Self {
        Self {
            status: decoder_status(data),
            file: OPENH264_FILE.to_owned(),
            notice: CISCO_NOTICE.to_owned(),
            helper_found: helper_path().is_ok(),
            look_cost: None,
            licence: crate::camera_fetch::licence_text(data),
        }
    }
}

/// A picture taken now: shown, stored nowhere.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CameraPicture {
    pub width: u32,
    pub height: u32,
    /// The preview, a PNG, in base64.
    pub preview_png_base64: String,
    /// When the picture arrived from the camera.
    pub taken_at_ms: i64,
    /// Whether the watch view shows key pictures alone, because the decoder could not follow
    /// the camera's moving picture. Never set for a single picture.
    pub key_pictures_only: bool,
}

/// Removes the fetched decoder and its licence, regular files only; nothing to remove is not
/// an error.
pub fn remove_decoder(data: &DataDir) -> std::io::Result<()> {
    remove_file(&decoder_path(data))?;
    remove_file(&decoder_dir(data).join(crate::camera_fetch::LICENCE_FILE))
}

/// Removes one file; nothing there is fine, a folder is refused.
fn remove_file(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(meta) if meta.is_dir() => Err(std::io::Error::other("not a file")),
        Ok(_) => std::fs::remove_file(path),
    }
}

impl DecodeError {
    /// What the person is told: the error's own sentence, with a capital and a full stop.
    pub fn sentence(&self) -> String {
        let text = self.to_string();
        let mut chars = text.chars();
        let first = chars
            .next()
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or_default();
        format!("{first}{}.", chars.as_str())
    }
}

/// Whether a decoder is pinned for the system Hotend runs on.
pub const fn available_here() -> bool {
    cfg!(all(target_os = "linux", target_arch = "x86_64"))
}

/// `<data>/codecs/openh264/`.
pub fn decoder_dir(data: &DataDir) -> PathBuf {
    data.root().join("codecs").join("openh264")
}

/// `<data>/codecs/openh264/libopenh264-2.7.0-linux64.8.so`.
pub fn decoder_path(data: &DataDir) -> PathBuf {
    decoder_dir(data).join(OPENH264_FILE)
}

/// Where the decoder stands: the file is hashed now.
pub fn decoder_status(data: &DataDir) -> DecoderStatus {
    if !available_here() {
        return DecoderStatus::NotAvailable;
    }
    status_of(&decoder_path(data), OPENH264_SHA256)
}

/// The status of the file at `path` against the SHA-256 `expected`.
fn status_of(path: &Path, expected: &str) -> DecoderStatus {
    match std::fs::symlink_metadata(path) {
        Err(_) => DecoderStatus::NotFetched,
        Ok(meta) if !meta.is_file() => DecoderStatus::Differs,
        Ok(_) => match file_sha256(path) {
            Some(sha) if sha == expected => DecoderStatus::Ready,
            _ => DecoderStatus::Differs,
        },
    }
}

fn file_sha256(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > 16 * 1024 * 1024 {
        return None;
    }
    std::fs::read(path).ok().map(|bytes| sha256_hex(&bytes))
}

/// Why a still was not decoded. Each says a plain sentence; none names a path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    #[error("the video decoder is not fetched")]
    NotFetched,
    #[error("the video decoder's file is not the one Hotend expects, so it is not used")]
    Differs,
    #[error("no video decoder is available for this system yet")]
    NotAvailable,
    #[error("the decode helper is missing from this installation")]
    NoHelper,
    #[error("the still is larger than Hotend decodes")]
    StillTooLarge,
    #[error("the camera's picture held no whole picture")]
    NoPicture,
    #[error("the decoder could not read the camera's picture")]
    DecoderRefused,
    #[error("the decoder library could not be loaded")]
    LibraryRefused,
    #[error("the camera's picture is larger than Hotend takes")]
    TooLarge,
    #[error("the decode helper could not be run safely: {0}")]
    Sandbox(String),
    #[error("the decode helper stopped at its limits")]
    Limits,
    #[error("the decode helper failed")]
    Failed,
    #[error("the decode helper's picture is not what was asked for: {0}")]
    Untrusted(&'static str),
}

/// The helper: in a debug build [`HELPER_ENV`] when set, else beside the current executable.
pub fn helper_path() -> Result<PathBuf, DecodeError> {
    if cfg!(debug_assertions)
        && let Some(path) = std::env::var_os(HELPER_ENV).filter(|p| !p.is_empty())
    {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(DecodeError::NoHelper)
        };
    }
    DECODER
        .beside()
        .filter(|path| path.is_file())
        .ok_or(DecodeError::NoHelper)
}

/// The decoder file to use: there, and its SHA-256 the pinned one, checked now.
pub fn checked_decoder(data: &DataDir) -> Result<PathBuf, DecodeError> {
    match decoder_status(data) {
        DecoderStatus::Ready => Ok(decoder_path(data)),
        DecoderStatus::NotFetched => Err(DecodeError::NotFetched),
        DecoderStatus::Differs => Err(DecodeError::Differs),
        DecoderStatus::NotAvailable => Err(DecodeError::NotAvailable),
    }
}

/// Decodes one still (Annex B bytes) into PNG bytes with the helper in the sandbox. The job
/// folder is a new one under `<data>/jobs/` and is removed when this returns.
pub async fn decode_still(
    data: &DataDir,
    helper: &Path,
    still: &[u8],
) -> Result<Vec<u8>, DecodeError> {
    if still.len() > MAX_STILL_BYTES {
        return Err(DecodeError::StillTooLarge);
    }
    let library = checked_decoder(data)?;
    decode_with(&library, &data.jobs_dir(), helper, still).await
}

/// [`decode_still`] with a library already checked.
async fn decode_with(
    library: &Path,
    jobs: &Path,
    helper: &Path,
    still: &[u8],
) -> Result<Vec<u8>, DecodeError> {
    let job = run_helper(library, jobs, helper, still, None).await?;
    let frame = read_capped(&job.path().join("frame.png"), MAX_FRAME_BYTES).ok_or(
        DecodeError::Untrusted("the picture could not be read whole"),
    )?;
    let (width, height) = crate::redraw::png_size(&frame)
        .ok_or(DecodeError::Untrusted("the picture is not a PNG"))?;
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(DecodeError::Untrusted("the picture's size is out of range"));
    }
    Ok(frame)
}

/// A watch picture: its size and its PNG, written by the core from checked pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmallPicture {
    pub width: u32,
    pub height: u32,
    pub png: Vec<u8>,
}

/// Decodes one still for the watch view: at most [`SMALL_SIDE`] on its long side. The decoder
/// file is checked as for [`decode_still`], at every picture.
pub async fn decode_small(
    data: &DataDir,
    helper: &Path,
    still: &[u8],
) -> Result<SmallPicture, DecodeError> {
    let library = checked_decoder(data)?;
    decode_small_with(&library, &data.jobs_dir(), helper, still).await
}

/// [`decode_small`] with a library already checked.
async fn decode_small_with(
    library: &Path,
    jobs: &Path,
    helper: &Path,
    still: &[u8],
) -> Result<SmallPicture, DecodeError> {
    let job = run_helper(library, jobs, helper, still, Some(SMALL)).await?;
    tokio::task::spawn_blocking(move || {
        let cap = 8 + u64::from(SMALL_SIDE) * u64::from(SMALL_SIDE) * 3;
        let bytes = read_capped(&job.path().join("frame.rgb"), cap).ok_or(
            DecodeError::Untrusted("the picture could not be read whole"),
        )?;
        small_picture(&bytes)
    })
    .await
    .map_err(|_| DecodeError::Failed)?
}

/// The helper's plain pixels as a PNG: the stated size must be in bounds, and the length
/// exactly what that size needs.
fn small_picture(bytes: &[u8]) -> Result<SmallPicture, DecodeError> {
    let word = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|four| four.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or(DecodeError::Untrusted("the picture states no size"))
    };
    let (width, height) = (word(0)?, word(4)?);
    if !(1..=SMALL_SIDE).contains(&width) || !(1..=SMALL_SIDE).contains(&height) {
        return Err(DecodeError::Untrusted("the picture's size is out of range"));
    }
    png_of(width, height, &bytes[8..])
}

/// `pixels`, 8-bit RGB rows of `width` by `height`, as a PNG.
pub(crate) fn png_of(width: u32, height: u32, pixels: &[u8]) -> Result<SmallPicture, DecodeError> {
    if pixels.len() != width as usize * height as usize * 3 {
        return Err(DecodeError::Untrusted(
            "the picture's length does not match its size",
        ));
    }
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    encoder
        .write_header()
        .and_then(|mut writer| {
            writer.write_image_data(pixels)?;
            writer.finish()
        })
        .map_err(|_| DecodeError::Failed)?;
    Ok(SmallPicture { width, height, png })
}

/// Runs the helper on one still in a job folder of its own, with `form` as its last argument
/// when given; the folder with what it wrote. The folder is removed when dropped.
async fn run_helper(
    library: &Path,
    jobs: &Path,
    helper: &Path,
    still: &[u8],
    form: Option<&str>,
) -> Result<tempfile::TempDir, DecodeError> {
    if still.len() > MAX_STILL_BYTES {
        return Err(DecodeError::StillTooLarge);
    }
    let job = tempfile::Builder::new()
        .prefix("camera-")
        .tempdir_in(jobs)
        .map_err(|_| DecodeError::Failed)?;
    let job_path = job.path().to_path_buf();
    std::fs::write(job_path.join("input.h264"), still).map_err(|_| DecodeError::Failed)?;
    let policy = Policy::new(Profile::Decoder, &job_path)
        .read_only(library)
        .read_only(helper);
    let arguments = [library.as_os_str(), job_path.as_os_str()]
        .into_iter()
        .chain(form.map(std::ffi::OsStr::new));
    let command = hotend_sandbox::command(&policy, helper, arguments)
        .map_err(|e| DecodeError::Sandbox(sandbox_class(&e)))?;
    let mut command = tokio::process::Command::from(command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(WAIT, command.status())
        .await
        .map_err(|_| DecodeError::Limits)?
        .map_err(|_| DecodeError::Failed)?;
    match helper_refusal(status.code()) {
        Some(refusal) => Err(refusal),
        None => Ok(job),
    }
}

/// What the helper's exit code says; none when it did what it was asked.
pub(crate) fn helper_refusal(code: Option<i32>) -> Option<DecodeError> {
    match code {
        Some(exit::DECODED) => None,
        Some(exit::NO_PICTURE) => Some(DecodeError::NoPicture),
        Some(exit::DECODER_REFUSED) => Some(DecodeError::DecoderRefused),
        Some(exit::LIBRARY_REFUSED) => Some(DecodeError::LibraryRefused),
        Some(exit::TOO_LARGE) => Some(DecodeError::TooLarge),
        Some(hotend_sandbox::error::EXIT_LIMIT | hotend_sandbox::error::EXIT_WALL_CLOCK) => {
            Some(DecodeError::Limits)
        }
        Some(hotend_sandbox::error::EXIT_SANDBOX_FAILED) => Some(DecodeError::Sandbox(
            "the sandbox could not be set up".into(),
        )),
        _ => Some(DecodeError::Failed),
    }
}

/// A regular file of at most `cap` bytes, never through a link.
fn read_capped(path: &Path, cap: u64) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > cap {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    (bytes.len() as u64 <= cap).then_some(bytes)
}

pub(crate) fn sandbox_class(error: &hotend_sandbox::SandboxError) -> String {
    match error {
        hotend_sandbox::SandboxError::LauncherNotFound { .. } => {
            "the sandbox launcher is missing".to_owned()
        }
        _ => "the sandbox refused the job".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::testutil::sandbox_usable;

    /// A PNG of 2 x 1 pixels, as the png crate writes it: signature, IHDR, IDAT, IEND.
    fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, 2, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&[255, 0, 0, 0, 0, 255]).unwrap();
        }
        out
    }

    /// `bytes` as printf octal escapes, for a script that writes them without starting any
    /// other program.
    fn octal(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("\\{b:03o}")).collect()
    }

    /// A stand-in helper: a shell script that uses built-ins only, so it stays one process.
    /// It checks it was called with the library and a job folder holding `input.h264`, then
    /// runs `body`.
    fn stand_in(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("hotend-decode");
        let script = format!(
            "#!/bin/sh\n[ $# -eq 2 ] || exit 2\n[ -f \"$1\" ] || exit 2\n\
             [ -f \"$2/input.h264\" ] || exit 2\ncd \"$2\" || exit 2\n{body}\n"
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    struct Setup {
        _tmp: tempfile::TempDir,
        library: PathBuf,
        jobs: PathBuf,
        tools: PathBuf,
    }

    fn setup() -> Setup {
        crate::testutil::ensure_launcher();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let library = root.join("libmadeup.so");
        std::fs::write(&library, b"not a library").unwrap();
        let jobs = root.join("jobs");
        let tools = root.join("tools");
        std::fs::create_dir_all(&jobs).unwrap();
        std::fs::create_dir_all(&tools).unwrap();
        Setup {
            _tmp: tmp,
            library,
            jobs,
            tools,
        }
    }

    async fn decode(setup: &Setup, body: &str) -> Result<Vec<u8>, DecodeError> {
        let helper = stand_in(&setup.tools, body);
        decode_with(&setup.library, &setup.jobs, &helper, b"\0\0\0\x01\x67").await
    }

    #[test]
    fn removing_the_decoder_removes_the_file_its_licence_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::resolve(Some(&tmp.path().join("d"))).unwrap();
        remove_decoder(&data).unwrap();
        std::fs::create_dir_all(decoder_dir(&data)).unwrap();
        std::fs::write(decoder_path(&data), b"made up").unwrap();
        let licence = decoder_dir(&data).join(crate::camera_fetch::LICENCE_FILE);
        std::fs::write(&licence, b"made up").unwrap();
        std::fs::write(decoder_dir(&data).join("other"), b"kept").unwrap();
        remove_decoder(&data).unwrap();
        assert!(!decoder_path(&data).exists());
        assert!(!licence.exists());
        assert!(decoder_dir(&data).join("other").exists());
        // The licence alone goes too.
        std::fs::write(&licence, b"made up").unwrap();
        remove_decoder(&data).unwrap();
        assert!(!licence.exists());
        let status = CameraDecoder::of(&data);
        assert_eq!(status.notice, CISCO_NOTICE);
        assert_eq!(status.file, OPENH264_FILE);
    }

    #[test]
    fn the_status_is_read_from_the_file_and_its_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(OPENH264_FILE);
        assert_eq!(status_of(&path, OPENH264_SHA256), DecoderStatus::NotFetched);
        std::fs::write(&path, b"made up").unwrap();
        assert_eq!(status_of(&path, OPENH264_SHA256), DecoderStatus::Differs);
        assert_eq!(
            status_of(&path, &sha256_hex(b"made up")),
            DecoderStatus::Ready
        );
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(status_of(&path, OPENH264_SHA256), DecoderStatus::Differs);
    }

    #[test]
    fn a_decoder_file_that_differs_is_not_used_and_nothing_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::resolve(Some(&tmp.path().join("d"))).unwrap();
        std::fs::create_dir_all(decoder_dir(&data)).unwrap();
        std::fs::write(decoder_path(&data), b"another file").unwrap();
        let expected = if available_here() {
            DecodeError::Differs
        } else {
            DecodeError::NotAvailable
        };
        assert_eq!(checked_decoder(&data), Err(expected));
    }

    #[tokio::test]
    async fn the_helpers_picture_is_returned_and_its_job_folder_removed() {
        if !sandbox_usable("the_helpers_picture_is_returned_and_its_job_folder_removed") {
            return;
        }
        let setup = setup();
        let png = tiny_png();
        let body = format!("printf '{}' > frame.png\nexit 0", octal(&png));
        assert_eq!(decode(&setup, &body).await, Ok(png));
        assert_eq!(std::fs::read_dir(&setup.jobs).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn each_exit_code_of_the_helper_is_its_own_refusal() {
        if !sandbox_usable("each_exit_code_of_the_helper_is_its_own_refusal") {
            return;
        }
        let setup = setup();
        for (code, error) in [
            (exit::NO_PICTURE, DecodeError::NoPicture),
            (exit::DECODER_REFUSED, DecodeError::DecoderRefused),
            (exit::LIBRARY_REFUSED, DecodeError::LibraryRefused),
            (exit::TOO_LARGE, DecodeError::TooLarge),
            (exit::USAGE, DecodeError::Failed),
            (77, DecodeError::Failed),
        ] {
            assert_eq!(decode(&setup, &format!("exit {code}")).await, Err(error));
        }
        assert_eq!(std::fs::read_dir(&setup.jobs).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_picture_that_is_not_a_png_or_is_too_large_is_not_taken() {
        if !sandbox_usable("a_picture_that_is_not_a_png_or_is_too_large_is_not_taken") {
            return;
        }
        let setup = setup();
        assert!(matches!(
            decode(&setup, "printf 'GIF89a' > frame.png\nexit 0").await,
            Err(DecodeError::Untrusted(_))
        ));
        assert!(matches!(
            decode(&setup, "exit 0").await,
            Err(DecodeError::Untrusted(_))
        ));
        // A PNG header that claims 5000 x 1 pixels.
        let mut png = tiny_png();
        png[16..20].copy_from_slice(&5000u32.to_be_bytes());
        let body = format!("printf '{}' > frame.png\nexit 0", octal(&png));
        assert!(matches!(
            decode(&setup, &body).await,
            Err(DecodeError::Untrusted(_))
        ));
    }

    /// A helper's small picture: the stated size, then `length` bytes.
    fn pixels(width: u32, height: u32, length: usize) -> Vec<u8> {
        let mut out = width.to_le_bytes().to_vec();
        out.extend_from_slice(&height.to_le_bytes());
        out.extend((0..length).map(|at| at as u8));
        out
    }

    #[test]
    fn a_watch_picture_is_taken_only_at_its_exact_length_and_in_bounds() {
        let good = small_picture(&pixels(4, 3, 36)).unwrap();
        assert_eq!((good.width, good.height), (4, 3));
        let mut reader = png::Decoder::new(std::io::Cursor::new(&good.png))
            .read_info()
            .unwrap();
        let mut back = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut back).unwrap();
        assert_eq!((info.width, info.height), (4, 3));
        assert_eq!(back[..info.buffer_size()], pixels(4, 3, 36)[8..]);
        for wrong in [
            pixels(4, 3, 35),
            pixels(4, 3, 37),
            pixels(4, 3, 0),
            pixels(0, 3, 0),
            pixels(1025, 1, 3075),
            pixels(1, 1025, 3075),
            pixels(u32::MAX, u32::MAX, 3),
            vec![1, 0, 0, 0, 1],
            Vec::new(),
        ] {
            assert!(matches!(
                small_picture(&wrong),
                Err(DecodeError::Untrusted(_))
            ));
        }
    }

    #[tokio::test]
    async fn a_watch_picture_comes_from_the_helper_asked_for_its_small_form() {
        if !sandbox_usable("a_watch_picture_comes_from_the_helper_asked_for_its_small_form") {
            return;
        }
        let setup = setup();
        for (bytes, whole) in [(pixels(2, 1, 6), true), (pixels(2, 1, 5), false)] {
            let script = format!(
                "#!/bin/sh\n[ $# -eq 3 ] && [ \"$3\" = small ] || exit 2\ncd \"$2\" || exit 2\n\
                 printf '{}' > frame.rgb\nexit 0\n",
                octal(&bytes)
            );
            let helper = setup.tools.join("small");
            std::fs::write(&helper, script).unwrap();
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
            let still = b"\0\0\0\x01\x67";
            let got = decode_small_with(&setup.library, &setup.jobs, &helper, still).await;
            if whole {
                let got = got.unwrap();
                assert_eq!((got.width, got.height), (2, 1));
            } else {
                assert!(matches!(got, Err(DecodeError::Untrusted(_))));
            }
            assert_eq!(std::fs::read_dir(&setup.jobs).unwrap().count(), 0);
        }
    }

    #[tokio::test]
    async fn a_helper_that_reaches_the_decoder_task_limit_is_stopped() {
        if !sandbox_usable("a_helper_that_reaches_the_decoder_task_limit_is_stopped") {
            return;
        }
        let setup = setup();
        // Reach exactly three concurrent tasks, counting the helper shell and
        // the namespace reaper when present. Sequential children never overlap.
        let body = if hotend_sandbox::probe().unwrap().namespaces {
            "/bin/sleep 2 & wait"
        } else {
            "/bin/sleep 2 & /bin/sleep 2 & wait"
        };
        let result = decode(&setup, body).await;
        assert!(
            matches!(result, Err(DecodeError::Limits | DecodeError::Failed)),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn a_still_over_the_cap_is_refused_before_anything_runs() {
        let setup = setup();
        let helper = setup.tools.join("never-written");
        let big = vec![0u8; MAX_STILL_BYTES + 1];
        assert_eq!(
            decode_with(&setup.library, &setup.jobs, &helper, &big).await,
            Err(DecodeError::StillTooLarge)
        );
    }
}
