//! The camera test (feature `camera-test`, for the `camera_test` example only): a
//! receive-only look at the camera ports of the printer linked in a Hotend data folder, to
//! learn whether the camera can be read on the local network with the access code, on
//! which port and in which form. It is a development tool a person runs by hand; nothing in
//! the application or the command line calls it.
//!
//! Guarantees:
//! - The data folder's store is opened read only ([`Store::open_read_only`]): nothing is
//!   created, upgraded or written there, not even an audit row. A store at another schema
//!   than this build's is refused.
//! - The address, the serial, the certificate check and the access code come from the
//!   printer link code ([`crate::printer_lan`]) exactly as a status session gets them: the
//!   saved address and serial, the pin the person confirmed or the authorities file, and
//!   the access code from `BAMBU_LAN_ACCESS_CODE` or the secret store. Nothing is
//!   discovered and no other address is tried.
//! - First, the status link's word on the same access code: one connection to its port
//!   through the status listener ([`StatusListener`]), the certificate checked the same way,
//!   signed in and subscribed to the report topic as a status session is (nothing is
//!   published), then closed. It says whether the code was accepted, in fixed words.
//! - Each port is looked at by the printer layer's receive-only look
//!   ([`hotend_printer::lan::camera`]): one connection, the certificate checked, at most
//!   5 seconds of reading and a byte cap.
//! - The report and every error leave out the address, the serial, the access code and the
//!   fingerprint.
//! - At most one file of received bytes is kept, in the folder named, created new with
//!   mode 600: the bytes of the first port that delivers any. Nothing here opens or decodes
//!   it (it may be a picture of the person's room).

use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hotend_printer::lan::{LanError, ListenOptions, ListenTarget, StatusListener, Trust};
use hotend_printer::{AccessCode, Serial};

use hotend_printer::lan::camera::{
    CameraTarget, FRAMES_PORT, Form, Limits, PortReport, RTSP_PORT, look,
};

use crate::core::SecretBackend;
use crate::paths::DataDir;
use crate::printer_lan::{LanService, config_dir};
use crate::store::{Store, StoreError};

/// The candidate ports, in the order they are looked at. On one X2D the RTSP form was observed
/// to send pictures, once; the framed form is a guess for that printer.
pub const PORTS: [(u16, Form); 2] = [(RTSP_PORT, Form::Rtsp), (FRAMES_PORT, Form::Frames)];

/// Where to look and what to keep.
#[derive(Debug, Clone, Default)]
pub struct CameraTestOptions {
    /// The data folder (default: `HOTEND_DATA_DIR`, else the platform's folder).
    pub data_dir: Option<PathBuf>,
    /// The configuration folder (default: `HOTEND_CONFIG_DIR`, else the platform's).
    pub config_dir: Option<PathBuf>,
    /// Where the access code is kept when it is not in the environment.
    pub secrets: SecretBackend,
    /// The folder for the one file of received bytes; `None` keeps nothing.
    pub keep_dir: Option<PathBuf>,
    pub limits: Limits,
}

/// What the test found. Holds nothing that identifies the printer or the person.
#[derive(Debug, Clone)]
pub struct CameraTestReport {
    /// `pinned` or `ca_file`.
    pub trust: &'static str,
    /// `environment` or `secret_store`.
    pub code_source: &'static str,
    /// The status link's word on the access code ([`status_link`]).
    pub status_link: &'static str,
    pub ports: Vec<PortReport>,
    /// The kept file's name and size.
    pub kept: Option<(String, u64)>,
}

impl CameraTestReport {
    /// Plain lines a person can paste.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![
            "Hotend camera test (receive only)".to_owned(),
            format!(
                "certificate check: {}",
                match self.trust {
                    "ca_file" => "Bambu Lab's authorities file",
                    _ => "the certificate confirmed when the printer was linked",
                }
            ),
            format!(
                "access code: from {}",
                match self.code_source {
                    "environment" => "the environment",
                    _ => "Hotend's secret store",
                }
            ),
            format!("status link: {}", self.status_link),
        ];
        for port in &self.ports {
            lines.extend(port.lines());
        }
        lines.push(match &self.kept {
            Some((name, bytes)) => {
                format!("kept: {bytes} bytes in {name} (not opened; it may show your room)")
            }
            None => "kept: nothing".to_owned(),
        });
        lines
    }
}

/// Creates the file for received bytes: new, mode 600, in `dir` (made with mode 700 when
/// missing).
fn keep_file(dir: &Path, port: u16) -> Result<(PathBuf, std::fs::File), String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(|e| {
        format!(
            "the folder for received bytes cannot be made ({})",
            e.kind()
        )
    })?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let path = dir.join(format!("camera-{port}-{stamp}.bin"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options
        .open(&path)
        .map_err(|e| format!("the file for received bytes cannot be made ({})", e.kind()))?;
    Ok((path, file))
}

/// Why the store cannot be read, as a fixed sentence: never the store's own error text,
/// which may carry the database's path (and so the person's user name).
fn store_refusal(error: &StoreError) -> String {
    match error {
        StoreError::TooNew { found, supported } => format!(
            "the data folder's Hotend store has schema version {found}, newer than this test \
             reads ({supported}): another build of Hotend uses it"
        ),
        StoreError::Invalid(_) => "the data folder's Hotend store has an older schema than \
                                   this test reads: another build of Hotend uses it"
            .to_owned(),
        _ => "the data folder's Hotend store cannot be opened for reading".to_owned(),
    }
}

/// The status link's word on the stored access code: one connection to its port through
/// the status listener, with the X2D's profile (the printer Hotend links), signed in and
/// subscribed to the report topic (nothing is published), then closed. Fixed words: never
/// an address, a serial or the code.
fn status_link(ip: Ipv4Addr, serial: &Serial, trust: &Trust, code: AccessCode) -> &'static str {
    let Some(profile) = crate::profiles::printer_layer_profile(crate::profiles::DEFAULT_PRINTER_ID)
    else {
        return "could not be told (no printer profile)";
    };
    let Ok(target) = ListenTarget::new(ip, serial.clone(), &profile) else {
        return "could not be told (the saved address cannot be used)";
    };
    match StatusListener::connect(
        target,
        trust.clone(),
        code,
        profile,
        ListenOptions::default(),
    ) {
        Ok(listener) => {
            listener.close();
            "access code accepted"
        }
        Err(error) => status_words(&error),
    }
}

/// What a failed status sign-in says, in fixed words.
fn status_words(error: &LanError) -> &'static str {
    match error {
        LanError::AccessCodeRefused => "access code not accepted",
        LanError::Certificate(_) => "could not be told (another certificate than the linked one)",
        LanError::Tls(_) => "could not be told (the secure connection failed)",
        LanError::Unreachable(_) => "could not be told (no answer on the printer's status port)",
        LanError::NoReport => "could not be told (the printer sent no status)",
        _ => "could not be told",
    }
}

/// Runs the test. An error is one plain sentence that names nothing of the printer and no
/// path.
pub fn run(options: CameraTestOptions) -> Result<CameraTestReport, String> {
    let root = DataDir::locate(options.data_dir.as_deref())
        .map_err(|_| "no Hotend data folder can be found; set HOTEND_DATA_DIR".to_owned())?;
    let db = root.join("hotend.db");
    if !std::fs::symlink_metadata(&db).is_ok_and(|m| m.is_file()) {
        return Err(
            "the data folder holds no Hotend store; set HOTEND_DATA_DIR as Hotend's launcher \
             does"
                .to_owned(),
        );
    }
    let store = Store::open_read_only(&db).map_err(|e| store_refusal(&e))?;
    let lan = LanService::new(
        Arc::new(store),
        options.secrets.store(),
        config_dir(options.config_dir.as_deref()),
    );
    let inputs = lan.camera_inputs().map_err(str::to_owned)?;
    let crate::printer_lan::CameraInputs {
        ip,
        serial,
        trust,
        trust_mode,
        code_source,
        code,
        status_code,
    } = inputs;
    let status_link = status_link(ip, &serial, &trust, status_code);
    let mut report = CameraTestReport {
        trust: trust_mode,
        code_source,
        status_link,
        ports: Vec::new(),
        kept: None,
    };
    for (port, form) in PORTS {
        let target = CameraTarget::new(ip, port, serial.clone(), form)
            .map_err(|_| "the saved printer address is not on your own network".to_owned())?;
        let mut file = match (&options.keep_dir, &report.kept) {
            (Some(dir), None) => Some(keep_file(dir, port)?),
            _ => None,
        };
        let looked = look(
            &target,
            &trust,
            &code,
            options.limits,
            file.as_mut().map(|(_, file)| file as &mut dyn Write),
        );
        if let Some((path, mut file)) = file {
            let _ = file.flush();
            drop(file);
            if looked.bytes > 0 {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                report.kept = Some((name, looked.bytes));
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
        report.ports.push(looked);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::secrets::MemorySecretStore;
    use serde_json::json;
    use sha2::{Digest, Sha256};

    const SERIAL: &str = "20P0TEST00000004";
    const IP: &str = "192.168.77.41";

    fn digest(path: &Path) -> Vec<u8> {
        Sha256::digest(std::fs::read(path).unwrap()).to_vec()
    }

    fn options(dir: &Path) -> CameraTestOptions {
        CameraTestOptions {
            data_dir: Some(dir.join("data")),
            config_dir: Some(dir.join("config")),
            secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
            keep_dir: Some(dir.join("kept")),
            limits: Limits::default(),
        }
    }

    #[test]
    fn a_folder_without_a_store_is_refused_and_left_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let error = run(options(dir.path())).unwrap_err();
        assert!(error.contains("holds no Hotend store"), "{error}");
        assert!(!dir.path().join("data").exists(), "nothing was created");
    }

    #[test]
    fn the_store_is_read_without_a_write_and_refusals_name_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::resolve(Some(&dir.path().join("data"))).unwrap();
        {
            let store = Store::open(&data.db_path()).unwrap();
            store
                .set_setting("printer_lan", &json!({"ip": IP, "serial": SERIAL}))
                .unwrap();
        }
        let before = digest(&data.db_path());
        let options = options(dir.path());
        let error = run(options.clone()).unwrap_err();
        assert!(error.contains("certificate cannot be checked"), "{error}");
        assert!(!error.contains(IP) && !error.contains(SERIAL), "{error}");

        // A pin for this address and serial, and still no access code.
        {
            let store = Store::open(&data.db_path()).unwrap();
            store
                .set_setting(
                    "printer_lan_pin",
                    &json!({"ip": IP, "serial": SERIAL, "sha256": "ab".repeat(32),
                            "subject": format!("CN={SERIAL}"), "confirmed_at_ms": 1}),
                )
                .unwrap();
        }
        let before_pin = digest(&data.db_path());
        assert_ne!(before, before_pin);
        let error = run(options).unwrap_err();
        assert!(error.contains("no usable access code"), "{error}");
        assert!(!error.contains(IP) && !error.contains(SERIAL), "{error}");
        assert_eq!(
            digest(&data.db_path()),
            before_pin,
            "the store was not written"
        );
        assert!(!dir.path().join("kept").exists(), "nothing was kept");
        let store = Store::open_read_only(&data.db_path()).unwrap();
        assert!(store.set_setting("x", &json!(1)).is_err(), "writes fail");
    }

    #[test]
    fn the_link_gives_its_inputs_from_a_read_only_store_while_hotend_has_it_open() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::resolve(Some(&dir.path().join("data"))).unwrap();
        // Hotend's own connection stays open, as when the window runs.
        let writer = Store::open(&data.db_path()).unwrap();
        writer
            .set_setting("printer_lan", &json!({"ip": IP, "serial": SERIAL}))
            .unwrap();
        writer
            .set_setting(
                "printer_lan_pin",
                &json!({"ip": IP, "serial": SERIAL, "sha256": "ab".repeat(32),
                        "subject": format!("CN={SERIAL}"), "confirmed_at_ms": 1}),
            )
            .unwrap();
        let secrets: Arc<dyn crate::secrets::SecretStore> = Arc::new(MemorySecretStore::default());
        crate::printer_lan::store_access_code(&*secrets, "t3stc0de".to_owned()).unwrap();
        let reader = Store::open_read_only(&data.db_path()).unwrap();
        let lan = LanService::new(Arc::new(reader), secrets, Some(dir.path().join("config")));
        let inputs = lan.camera_inputs().unwrap();
        assert_eq!(inputs.ip.to_string(), IP);
        assert_eq!(inputs.serial.as_str(), SERIAL);
        assert_eq!(inputs.trust_mode, "pinned");
        assert_eq!(inputs.code_source, "secret_store");
        assert!(
            matches!(inputs.trust, hotend_printer::lan::Trust::Pinned(ref pin) if pin == &"ab".repeat(32))
        );
        drop(writer);
    }

    #[test]
    fn a_store_that_cannot_be_read_is_one_sentence_without_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(
            data.join("hotend.db"),
            b"this is not a database at all, not even close",
        )
        .unwrap();
        let error = run(options(dir.path())).unwrap_err();
        assert_eq!(
            error,
            "the data folder's Hotend store cannot be opened for reading"
        );
        // An older schema, then a newer one.
        std::fs::remove_file(data.join("hotend.db")).unwrap();
        {
            let connection = rusqlite::Connection::open(data.join("hotend.db")).unwrap();
            connection.pragma_update(None, "user_version", 1).unwrap();
        }
        let error = run(options(dir.path())).unwrap_err();
        assert!(error.contains("older schema"), "{error}");
        {
            let connection = rusqlite::Connection::open(data.join("hotend.db")).unwrap();
            connection
                .pragma_update(None, "user_version", 9999)
                .unwrap();
        }
        let error = run(options(dir.path())).unwrap_err();
        assert!(error.contains("schema version 9999"), "{error}");
        // A data folder that is not a folder.
        let error = run(CameraTestOptions {
            data_dir: Some(data.join("hotend.db").join("below")),
            ..options(dir.path())
        })
        .unwrap_err();
        assert!(error.contains("holds no Hotend store"), "{error}");
        let root = dir.path().to_string_lossy().into_owned();
        for line in [
            store_refusal(&StoreError::Invalid(format!("{root}/x"))),
            store_refusal(&StoreError::Sqlite(rusqlite::Error::InvalidPath(
                dir.path().join("hotend.db"),
            ))),
        ] {
            assert!(!line.contains(&root), "{line}");
        }
    }

    #[test]
    fn a_keep_folder_that_cannot_be_made_names_no_path() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, b"x").unwrap();
        let error = keep_file(&blocker.join("kept"), 322).unwrap_err();
        assert!(
            error.starts_with("the folder for received bytes cannot be made"),
            "{error}"
        );
        assert!(!error.contains(&*dir.path().to_string_lossy()), "{error}");
    }

    #[test]
    fn a_store_at_another_schema_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hotend.db");
        {
            let connection = rusqlite::Connection::open(&path).unwrap();
            connection.pragma_update(None, "user_version", 1).unwrap();
        }
        let error = Store::open_read_only(&path).unwrap_err().to_string();
        assert!(error.contains("schema version 1"), "{error}");
        let user_version: i64 = rusqlite::Connection::open(&path)
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(user_version, 1, "not upgraded");
        assert!(Store::open_read_only(&dir.path().join("missing.db")).is_err());
        assert!(!dir.path().join("missing.db").exists());
    }

    #[test]
    fn the_report_lines_name_nothing_of_the_printer() {
        let report = CameraTestReport {
            trust: "pinned",
            code_source: "secret_store",
            status_link: "access code accepted",
            ports: Vec::new(),
            kept: Some(("camera-322-1.bin".into(), 10)),
        };
        let text = report.lines().join("\n");
        assert!(
            text.contains("access code: from Hotend's secret store"),
            "{text}"
        );
        assert!(
            text.contains("kept: 10 bytes in camera-322-1.bin"),
            "{text}"
        );
        assert!(text.contains("status link: access code accepted"), "{text}");
    }

    #[test]
    fn the_status_link_says_its_word_in_fixed_words() {
        assert_eq!(
            status_words(&LanError::AccessCodeRefused),
            "access code not accepted"
        );
        for error in [
            LanError::Unreachable("192.168.77.41 timed out".into()),
            LanError::Tls("20P0TEST00000004 alert".into()),
        ] {
            let words = status_words(&error);
            assert!(words.starts_with("could not be told ("), "{words}");
            assert!(
                !words.contains(IP) && !words.contains("20P0TEST"),
                "{words}"
            );
        }
        // An address the status link may not use is told apart before anything connects.
        let code = AccessCode::new("t3stc0de".to_owned()).unwrap();
        let words = status_link(
            "8.8.8.8".parse().unwrap(),
            &Serial::new(SERIAL).unwrap(),
            &Trust::Pinned("ab".repeat(32)),
            code,
        );
        assert_eq!(
            words,
            "could not be told (the saved address cannot be used)"
        );
    }
}
