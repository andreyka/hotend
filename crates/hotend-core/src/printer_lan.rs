//! Read-only printer status over the local network (PROTOCOL.md "Printer status
//! (read-only)").
//!
//! Guarantees:
//! - The only connection made is the printer layer's [`StatusListener`]: MQTT over TLS to
//!   the one address the person configured (a private-range IPv4 address, never a name),
//!   subscribed to that printer's report topic. It has no way to publish, so no command, no
//!   `pushall` and no file ever reaches the printer from here. Developer Mode is not needed
//!   and stays off.
//! - The printer's certificate is always checked, one of two ways: against the person's
//!   own file of Bambu Lab's certificate authorities, `<config>/bambu-ca.pem` (resolved and
//!   read here; Hotend does not ship that file: it is Bambu Lab's, and OpenBambuAPI, the
//!   collection that publishes it, is under the GFDL), or against a pin: the SHA-256 of the
//!   certificate the person confirmed after a first look ([`LanService::probe`] shows it; only
//!   [`LanService::confirm`] stores it, and only the fingerprint that look returned). Later
//!   connections with another certificate are refused. There is no unchecked mode.
//! - The LAN access code comes from the environment variable [`ACCESS_CODE_ENV`] (kept in a
//!   file of the person's own, mode 600, and loaded in their shell before Hotend starts) or
//!   from the secret store, where it is
//!   write-only like a provider key. It travels as an [`AccessCode`], which cannot be
//!   printed, serialised or cloned, and is never part of a setting, an audit row, an event,
//!   an error or a log line. The text read from the environment is moved into the
//!   [`AccessCode`] (which wipes it on drop) without a copy, and no program Hotend starts
//!   inherits the variable (see [`ACCESS_CODE_ENV`]).
//! - The address and serial are not secrets and are stored on their own key (not in
//!   [`crate::Settings`]); the pin is stored on another key that only `confirm` writes.
//! - A printer is linked ([`PrinterLanSetup::linked`]) when its address and serial are set,
//!   an access code is there (environment or secret store) and its certificate can be
//!   checked (a pin for this address and serial, or the authorities file).
//! - Following ([`LanService::start`]) is supervised: one subscribe-only session at a time;
//!   after a drop or a failed attempt it tries again after 5, 10, 20, 40 and 80 seconds,
//!   then every 5 minutes, and back from 5 seconds once a session brought a report. A
//!   refused access code is tried once more after 30 seconds; a second refusal in a row
//!   stops trying, and so does a certificate that is not the printer's, at once. Each
//!   change is a [`PrinterLink`] (`CoreEvent::PrinterLink`), its reason one plain line.
//!   The one-shot read ([`LanService::read`]) keeps its single attempt.
//! - The core enables the printer layer's `lan-status` feature only, never `lan`: the
//!   commanding transport (`LanPrinter`, command publishing, the FTPS upload and its
//!   `suppaftp` client) is not compiled into the application. These two examples check it
//!   in every workspace test run: the listener is there, the commanding printer is not.
//!
//! ```
//! use hotend_printer::lan::StatusListener;
//! ```
//!
//! ```compile_fail
//! use hotend_printer::lan::StatusListener;
//! use hotend_printer::lan::LanPrinter; // only with the `lan` feature
//! ```

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use hotend_printer::lan::tls::Issuers;
use hotend_printer::lan::{
    LanError, ListenOptions, ListenTarget, StatusListener, Trust, parse_listen_address,
    probe_certificate,
};
use hotend_printer::{AccessCode, PrinterProfile, PrinterStatus, Serial};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::core::CoreError;
use crate::printing::{Follower, LanPrinterStatus};
use crate::secrets::{RevealToken, Secret, SecretStore, SecretStoreKind};
use crate::store::{NewAudit, Store};
use crate::util::{now_ms, truncate};

/// The environment variable the access code is read from first. The sandbox starts children
/// with an empty environment, and a program started outside it for a link or a file has it
/// removed with the API keys ([`crate::secrets::without_secret_env`]). It cannot be removed
/// from this process's own environment (`std::env::remove_var` is unsound while other threads
/// run), which the web view's own helper processes inherit.
pub const ACCESS_CODE_ENV: &str = hotend_printer::secret::ACCESS_CODE_ENV;
/// The secret-store name of the access code.
pub const ACCESS_CODE_SECRET: &str = "printer-lan.access-code";
/// The file of Bambu Lab's certificate authorities, in Hotend's configuration folder.
pub const CA_FILE_NAME: &str = "bambu-ca.pem";
/// Environment variable that overrides Hotend's configuration folder.
pub const CONFIG_DIR_ENV: &str = "HOTEND_CONFIG_DIR";
/// Store key of the address and serial.
const ADDRESS_KEY: &str = "printer_lan";
/// Store key of the confirmed certificate.
const PIN_KEY: &str = "printer_lan_pin";
/// What a certificate's subject can and cannot prove, said wherever one is shown.
pub const SUBJECT_NOTE: &str = "The subject names the printer's serial number, which the \
    printer announces on the network, so any device can make a certificate that names it: \
    the subject alone proves nothing. Confirming pins this exact certificate (its SHA-256): \
    later connections must present the same one or are refused. Confirm only on a network \
    you trust, ideally right after checking that the printer is on and its serial matches \
    its screen. With Bambu Lab's certificate authorities in the configuration folder, the \
    certificate is checked against them instead and needs no confirmation.";

/// Hotend's configuration folder: `explicit`, else `HOTEND_CONFIG_DIR`, else the user's
/// configuration folder plus `hotend` (`~/.config/hotend` on Linux).
pub fn config_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = explicit {
        return Some(dir.to_path_buf());
    }
    if let Some(dir) = std::env::var_os(CONFIG_DIR_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    directories::BaseDirs::new().map(|dirs| dirs.config_dir().join("hotend"))
}

/// The printer on the local network whose status Hotend reads. Not a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrinterLanAddress {
    /// A private-range IPv4 address, as four numbers.
    pub ip: String,
    /// The printer's serial number, upper case.
    pub serial: String,
}

impl PrinterLanAddress {
    /// Checks and normalises what the person typed. Errors never repeat the text.
    pub fn new(ip: &str, serial: &str) -> Result<Self, String> {
        let ip = parse_listen_address(ip).map_err(|error| error.to_string())?;
        let serial = Serial::new(serial).map_err(|_| {
            "the printer's serial number is 8 to 32 letters and digits, as shown on the \
             printer's screen"
                .to_owned()
        })?;
        Ok(Self {
            ip: ip.to_string(),
            serial: serial.as_str().to_owned(),
        })
    }

    fn parsed(&self) -> Result<(Ipv4Addr, Serial), CoreError> {
        let checked = Self::new(&self.ip, &self.serial).map_err(CoreError::InvalidInput)?;
        let ip = parse_listen_address(&checked.ip)
            .map_err(|error| CoreError::InvalidInput(error.to_string()))?;
        let serial = Serial::new(&checked.serial)
            .map_err(|error| CoreError::InvalidInput(error.to_string()))?;
        Ok((ip, serial))
    }
}

/// The certificate the person confirmed. Not a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CertificatePin {
    pub ip: String,
    pub serial: String,
    /// SHA-256 of the DER certificate, lower-case hex.
    pub sha256: String,
    pub subject: String,
    pub confirmed_at_ms: i64,
}

/// What a first look at the printer's certificate found, for the person to confirm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrinterCertificate {
    pub ip: String,
    pub serial: String,
    /// SHA-256 of the DER certificate, lower-case hex.
    pub sha256: String,
    pub subject: String,
    pub issuer: String,
    /// What the subject can and cannot prove ([`SUBJECT_NOTE`]).
    pub note: String,
}

/// How status reading is set up now. Never the access code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrinterLanSetup {
    pub address: Option<PrinterLanAddress>,
    /// `ca_file` (Bambu Lab's authorities from the configuration folder), `pinned` (a
    /// confirmed certificate for this address and serial) or `unconfirmed`.
    pub trust: String,
    /// Where Hotend looks for Bambu Lab's certificate authorities.
    pub ca_file: Option<PathBuf>,
    pub pin: Option<CertificatePin>,
    /// `environment` (BAMBU_LAN_ACCESS_CODE), `secret_store`, `missing` or `unreadable`.
    pub access_code: String,
    /// Where a code typed in Hotend would be kept: `keychain`, `file`, `memory`, or
    /// `environment`, which stores nothing (the code must then be in BAMBU_LAN_ACCESS_CODE).
    pub access_code_store: SecretStoreKind,
    /// Whether the core is following the printer now.
    pub watching: bool,
    /// Whether the printer is linked: address and serial, an access code (environment or
    /// secret store) and a way to check its certificate (pin or authorities file).
    pub linked: bool,
    /// The state of the supervised connection, once following started.
    pub link: Option<PrinterLink>,
}

/// The state of the supervised connection to the printer (`CoreEvent::PrinterLink`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrinterLink {
    /// `connecting`, `connected`, `not_connected` (another attempt follows) or `stopped`
    /// (no further attempt until the person starts again).
    pub state: String,
    /// Why it is not connected: one plain line, never the access code.
    pub reason: Option<String>,
    /// Seconds until the next attempt, while `not_connected`.
    pub retry_in_s: Option<u64>,
}

/// The pauses before another attempt, in seconds, then [`RETRY_LATER_S`] after each.
pub const RETRY_STEPS_S: [u64; 5] = [5, 10, 20, 40, 80];
/// The pause between attempts once [`RETRY_STEPS_S`] are used up.
pub const RETRY_LATER_S: u64 = 300;
/// The pause before the one more try after a refused access code.
pub const REFUSED_RETRY_S: u64 = 30;
/// Why the supervisor stopped after two refusals in a row.
pub const REFUSED_TWICE: &str = "the printer refused the access code twice in a row; read it again from the printer's screen and store it again. Hotend stopped trying";
/// Why the supervisor stopped when the person stopped it.
pub const STOPPED_BY_PERSON: &str = "Hotend stopped listening to the printer";
/// Why the supervisor stopped when another address or serial was saved.
pub const ADDRESS_CHANGED: &str =
    "the printer's address or serial changed; Hotend listens again once that printer is linked";

/// The pause before attempt `attempt` (from 0) after a drop or a failure.
fn retry_after_s(attempt: usize) -> u64 {
    RETRY_STEPS_S.get(attempt).copied().unwrap_or(RETRY_LATER_S)
}

/// What kind of failure a connection attempt met, for the supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LinkFailure {
    /// The printer refused the access code.
    Refused,
    /// The certificate is not the printer's (or cannot be checked): never retried.
    Certificate,
    /// Something only the person can change (address, code, trust): never retried.
    Setup,
    /// The printer could not be reached or dropped the attempt: retried with pauses.
    Other,
}

/// A failed connection attempt: its kind and the error as the person reads it.
#[derive(Debug)]
pub(crate) struct LinkError {
    pub(crate) failure: LinkFailure,
    pub(crate) error: CoreError,
}

impl LinkError {
    fn setup(error: CoreError) -> Self {
        Self {
            failure: LinkFailure::Setup,
            error,
        }
    }
}

/// The kind of a printer-layer failure.
fn failure_of(error: &LanError) -> LinkFailure {
    match error {
        LanError::AccessCodeRefused => LinkFailure::Refused,
        LanError::Certificate(_) => LinkFailure::Certificate,
        LanError::NoIssuers(_)
        | LanError::NotAllowed(_)
        | LanError::NotPrivate(_)
        | LanError::NotAnAddress
        | LanError::Profile(_) => LinkFailure::Setup,
        _ => LinkFailure::Other,
    }
}

/// Opens one session for the supervisor: the printer, or a script in tests.
pub(crate) trait Connector: Send {
    fn connect(&mut self) -> Result<Box<dyn StatusSource>, LinkError>;
}

/// Connects to the configured printer through the service, while it exists.
struct LiveConnector {
    lan: Weak<LanService>,
    profile: PrinterProfile,
}

impl Connector for LiveConnector {
    fn connect(&mut self) -> Result<Box<dyn StatusSource>, LinkError> {
        let lan = self
            .lan
            .upgrade()
            .ok_or_else(|| LinkError::setup(CoreError::Setup("Hotend is closing".to_owned())))?;
        let listener = lan.listen_classified(&self.profile, false)?;
        Ok(Box::new(ListenerSource(listener)))
    }
}

/// How one session ended.
enum SessionEnd {
    /// Stopped by the person.
    Stopped,
    /// Ended by itself; `reported` when it brought at least one report.
    Ended { why: String, reported: bool },
}

/// Follows `source` until it ends or `stop` is set: every report is matched and kept as the
/// latest. Dropping the source ends the session (DISCONNECT).
fn run_session(
    mut source: Box<dyn StatusSource>,
    follower: &mut Follower,
    latest: &Mutex<Option<LanPrinterStatus>>,
    stop: &AtomicBool,
    store: &Store,
) -> SessionEnd {
    let mut after = 0;
    let ended = loop {
        if stop.load(Ordering::SeqCst) {
            break None;
        }
        let update = source.wait(after, Duration::from_millis(250));
        if update.status.reports > after || update.ended.is_some() {
            after = update.status.reports;
            let view = follower.observe(&update.status, update.connected, update.ended.clone());
            *lock(latest) = Some(view);
            if update.ended.is_some() {
                break update.ended;
            }
        }
    };
    drop(source);
    let _ = store.audit(NewAudit {
        kind: "printer_lan",
        name: "session_end".to_owned(),
        outcome: "ok".to_owned(),
        detail: json!({"why": ended.as_deref().map_or("stopped", |why| why)}),
        ..NewAudit::default()
    });
    match ended {
        None => SessionEnd::Stopped,
        Some(why) => SessionEnd::Ended {
            why,
            reported: after > 0,
        },
    }
}

/// One audit row of the printer's network part. A failure's words are clipped.
fn audit_lan(store: &Store, name: &str, outcome: Result<(), &str>, detail: Value) {
    let mut detail = detail;
    if let (Err(why), Some(object)) = (outcome, detail.as_object_mut()) {
        object.insert("error".to_owned(), Value::from(truncate(why, 600)));
    }
    let _ = store.audit(NewAudit {
        kind: "printer_lan",
        name: name.to_owned(),
        outcome: if outcome.is_ok() { "ok" } else { "failed" }.to_owned(),
        detail,
        ..NewAudit::default()
    });
}

/// A run of failed attempts in a row, for the audit: one row when it starts, with its
/// reason, and one when it ends, with the number of attempts, instead of a row per attempt.
#[derive(Default)]
struct Streak(u32);

impl Streak {
    fn failed(&mut self, store: &Store, why: &str) {
        if self.0 == 0 {
            audit_lan(store, "link_failing", Err(why), json!({}));
        }
        self.0 += 1;
    }

    /// `ended`: `connected` or `stopped`.
    fn end(&mut self, store: &Store, ended: &str) {
        if self.0 > 0 {
            audit_lan(
                store,
                "link_failing_ended",
                Ok(()),
                json!({"attempts": self.0, "ended": ended}),
            );
        }
        self.0 = 0;
    }
}

/// Records and sends a change of the link.
fn tell(
    link: &Mutex<Option<PrinterLink>>,
    follower: &Follower,
    state: &str,
    reason: Option<&str>,
    retry_in_s: Option<u64>,
) {
    let now = PrinterLink {
        state: state.to_owned(),
        reason: reason.map(|why| crate::research::plain(why, 300)),
        retry_in_s,
    };
    *lock(link) = Some(now.clone());
    follower.emit_link(now);
}

/// Waits `wait`, or less when `stop` is set; false when it was.
fn pause(stop: &AtomicBool, wait: Duration) -> bool {
    let until = std::time::Instant::now() + wait;
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        let now = std::time::Instant::now();
        if now >= until {
            return true;
        }
        std::thread::sleep((until - now).min(Duration::from_millis(50)));
    }
}

/// Where the status reports come from: the LAN listener, or a scripted source in tests.
pub(crate) trait StatusSource: Send {
    /// Waits until a report newer than `after` was merged, the session ended, or `timeout`
    /// passed.
    fn wait(&mut self, after: u64, timeout: Duration) -> SourceUpdate;
}

/// One look at a [`StatusSource`].
#[derive(Debug, Clone, Default)]
pub(crate) struct SourceUpdate {
    pub(crate) status: PrinterStatus,
    pub(crate) connected: bool,
    pub(crate) ended: Option<String>,
}

struct ListenerSource(StatusListener);

impl StatusSource for ListenerSource {
    fn wait(&mut self, after: u64, timeout: Duration) -> SourceUpdate {
        let state = self.0.wait_for_update(after, timeout);
        SourceUpdate {
            status: state.status,
            connected: state.connected,
            ended: state.ended,
        }
    }
}

struct Watch {
    stop: Arc<AtomicBool>,
    /// Why it was stopped, for the supervisor's last word.
    why: Arc<Mutex<&'static str>>,
    thread: JoinHandle<()>,
}

impl Watch {
    /// Whether the session still runs (it ends by itself when the printer goes away).
    fn running(&self) -> bool {
        !self.thread.is_finished()
    }
}

/// The core's side of printer status: setup, certificate, access code and the session.
pub(crate) struct LanService {
    store: Arc<Store>,
    secrets: Arc<dyn SecretStore>,
    config_dir: Option<PathBuf>,
    /// The last first look, for `confirm`.
    probed: Mutex<Option<PrinterCertificate>>,
    watch: Mutex<Option<Watch>>,
    latest: Arc<Mutex<Option<LanPrinterStatus>>>,
    /// The state of the supervised connection.
    link: Arc<Mutex<Option<PrinterLink>>>,
    /// Reads one environment variable (replaced in tests).
    env: EnvLookup,
}

/// How [`LanService`] reads one environment variable.
type EnvLookup = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

impl Drop for LanService {
    fn drop(&mut self) {
        if let Some(watch) = lock(&self.watch).take() {
            watch.stop.store(true, Ordering::SeqCst);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Refuses while a session runs; a session that ended by itself is cleared (its thread
/// joined) so that a new one can start. Called with the watch lock held.
fn clear_ended(watch: &mut Option<Watch>) -> Result<(), CoreError> {
    if watch.as_ref().is_some_and(Watch::running) {
        return Err(CoreError::InvalidInput(
            "already running: Hotend is already following the printer's status; stop it \
             first to start again"
                .to_owned(),
        ));
    }
    if let Some(ended) = watch.take() {
        let _ = ended.thread.join();
    }
    Ok(())
}

/// A printer-layer error as the person reads it; it never holds the access code.
fn lan_error(error: &LanError) -> CoreError {
    CoreError::NotConfigured(truncate(&error.to_string(), 600))
}

fn not_set_up() -> CoreError {
    CoreError::NotConfigured(
        "no printer address is set for reading its status: give the printer's IP address on \
         your network and its serial number (shown on the printer's screen) first"
            .to_owned(),
    )
}

fn no_access_code() -> CoreError {
    CoreError::NotConfigured(format!(
        "no LAN access code is available: set {ACCESS_CODE_ENV} in Hotend's environment \
         (keep it in a file of your own with mode 600, for example \
         ~/.config/hotend/bambu-lan.env, and load it in your shell before starting Hotend) or \
         store it through the write-only access-code setting. The code is shown on the \
         printer's screen"
    ))
}

/// What a camera still needs from the link ([`crate::camera`]). No `Debug`: it holds the
/// address, the serial and the pin.
pub(crate) struct StillInputs {
    pub(crate) link: StillLink,
    pub(crate) code: AccessCode,
}

/// The same without the access code. No `Debug`: it holds the address, the serial and the pin.
pub(crate) struct StillLink {
    pub(crate) ip: Ipv4Addr,
    pub(crate) serial: Serial,
    pub(crate) trust: Trust,
}

impl LanService {
    /// The linked printer's address, serial, certificate check and access code, settled the
    /// way a status session settles them, without connecting. Each refusal is a fixed
    /// sentence for the person: it never names the address, the serial or a fingerprint.
    pub(crate) fn still_inputs(&self) -> Result<StillInputs, &'static str> {
        Ok(StillInputs {
            link: self.still_link()?,
            code: self.still_code()?,
        })
    }

    /// The access code alone, read now.
    pub(crate) fn still_code(&self) -> Result<AccessCode, &'static str> {
        self.access_code().map_err(
            |_| "Hotend has no access code for the printer: enter it in Settings, Printer.",
        )
    }

    /// [`LanService::still_inputs`] without the access code, which is not read: what the watch
    /// view checks on every call, while only opening a connection needs the code.
    pub(crate) fn still_link(&self) -> Result<StillLink, &'static str> {
        let address = self.address().ok().flatten().ok_or(
            "The printer is not linked: link it in Settings, Printer, before using its camera.",
        )?;
        let (ip, serial) = address
            .parsed()
            .map_err(|_| "The saved printer address or serial cannot be used.")?;
        let (trust, _) = self.trust(&address).map_err(|_| {
            "The printer's certificate cannot be checked: confirm it again in Settings, Printer."
        })?;
        Ok(StillLink { ip, serial, trust })
    }
}

/// What the camera test needs from the link ([`crate::camera_test`]). No `Debug`: it holds
/// the address, the serial and the pin.
#[cfg(feature = "camera-test")]
pub(crate) struct CameraInputs {
    pub(crate) ip: Ipv4Addr,
    pub(crate) serial: Serial,
    pub(crate) trust: Trust,
    /// `ca_file` or `pinned`.
    pub(crate) trust_mode: &'static str,
    /// `environment` or `secret_store`.
    pub(crate) code_source: &'static str,
    pub(crate) code: AccessCode,
    /// The same code once more, for the status link's sign-in.
    pub(crate) status_code: AccessCode,
}

#[cfg(feature = "camera-test")]
impl LanService {
    /// The linked printer's address, serial, certificate check and access code, settled the
    /// way a status session settles them ([`LanService::listen_classified`]), without
    /// connecting and without an audit row. Each refusal is a fixed sentence: it never names
    /// the address, the serial or a fingerprint.
    pub(crate) fn camera_inputs(&self) -> Result<CameraInputs, &'static str> {
        let address = self
            .address()
            .ok()
            .flatten()
            .ok_or("the printer is not linked: no address and serial are saved in Hotend")?;
        let (ip, serial) = address
            .parsed()
            .map_err(|_| "the saved printer address or serial cannot be used")?;
        let (trust, trust_mode) = self.trust(&address).map_err(|_| {
            "the printer's certificate cannot be checked: it has not been confirmed for the \
             saved address, or the certificate authorities file cannot be used"
        })?;
        let no_code = |_| {
            "there is no usable access code: neither BAMBU_LAN_ACCESS_CODE nor Hotend's \
             secret store holds one (run this where Hotend itself starts)"
        };
        let code = self.access_code().map_err(no_code)?;
        let status_code = self.access_code().map_err(no_code)?;
        Ok(CameraInputs {
            ip,
            serial,
            trust,
            trust_mode,
            code_source: self.access_code_source(),
            code,
            status_code,
        })
    }
}

impl LanService {
    pub(crate) fn new(
        store: Arc<Store>,
        secrets: Arc<dyn SecretStore>,
        config_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            store,
            secrets,
            config_dir,
            probed: Mutex::new(None),
            watch: Mutex::new(None),
            latest: Arc::new(Mutex::new(None)),
            link: Arc::new(Mutex::new(None)),
            env: Box::new(|name| std::env::var(name).ok()),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_env_for_tests(
        &mut self,
        env: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) {
        self.env = Box::new(env);
    }

    fn audit(&self, name: &str, outcome: Result<(), &str>, detail: Value) {
        audit_lan(&self.store, name, outcome, detail);
    }

    fn ca_file(&self) -> Option<PathBuf> {
        self.config_dir.as_ref().map(|dir| dir.join(CA_FILE_NAME))
    }

    pub(crate) fn address(&self) -> Result<Option<PrinterLanAddress>, CoreError> {
        Ok(self
            .store
            .setting(ADDRESS_KEY)?
            .filter(|value| !value.is_null())
            .and_then(|value| serde_json::from_value(value).ok()))
    }

    fn pin(&self) -> Result<Option<CertificatePin>, CoreError> {
        Ok(self
            .store
            .setting(PIN_KEY)?
            .filter(|value| !value.is_null())
            .and_then(|value| serde_json::from_value(value).ok()))
    }

    /// The pin, when it is for this address and serial.
    fn pin_for(&self, address: &PrinterLanAddress) -> Result<Option<CertificatePin>, CoreError> {
        Ok(self
            .pin()?
            .filter(|pin| pin.ip == address.ip && pin.serial == address.serial))
    }

    /// Saves the printer's address and serial. A pin for another pair no longer applies (it
    /// is kept, and used again if the pair is set back). Another pair than the one saved
    /// stops a running listener first, so a session to the old address is never shown as the
    /// printer now set up; listening starts again once the new pair is linked (it needs its
    /// own confirmed certificate). Blocking: it may wait for the listener's thread.
    pub(crate) fn set_address(
        &self,
        ip: &str,
        serial: &str,
    ) -> Result<PrinterLanAddress, CoreError> {
        let address = PrinterLanAddress::new(ip, serial).map_err(CoreError::InvalidInput)?;
        if self.address()?.as_ref() != Some(&address) {
            self.stop_because(ADDRESS_CHANGED);
        }
        self.store.set_setting(ADDRESS_KEY, &json!(address))?;
        self.audit(
            "address_set",
            Ok(()),
            json!({"ip": address.ip, "serial": address.serial}),
        );
        Ok(address)
    }

    pub(crate) fn clear_address(&self) -> Result<(), CoreError> {
        self.store.set_setting(ADDRESS_KEY, &Value::Null)?;
        self.audit("address_cleared", Ok(()), json!({}));
        Ok(())
    }

    /// Where the access code would come from now. Never the code.
    pub(crate) fn access_code_source(&self) -> &'static str {
        if (self.env)(ACCESS_CODE_ENV).is_some_and(|code| AccessCode::new(code).is_ok()) {
            return "environment";
        }
        match self.secrets.is_set(ACCESS_CODE_SECRET) {
            Ok(true) => "secret_store",
            Ok(false) => "missing",
            Err(_) => "unreadable",
        }
    }

    /// The access code: the environment first, then the secret store.
    fn access_code(&self) -> Result<AccessCode, CoreError> {
        if let Some(code) = (self.env)(ACCESS_CODE_ENV) {
            return AccessCode::new(code).map_err(|_| {
                CoreError::NotConfigured(format!(
                    "{ACCESS_CODE_ENV} is set but does not hold an access code (6 to 32 \
                     letters and digits, as shown on the printer's screen)"
                ))
            });
        }
        let secret = self
            .secrets
            .reveal(ACCESS_CODE_SECRET, &RevealToken::new())?
            .ok_or_else(no_access_code)?;
        AccessCode::new(secret.expose().to_owned()).map_err(|_| no_access_code())
    }

    /// Stores the access code. Write-only: nothing returns it.
    pub(crate) fn set_access_code(&self, code: String) -> Result<(), CoreError> {
        let outcome = store_access_code(&*self.secrets, code);
        self.audit(
            "access_code",
            outcome.as_ref().map(|_| ()).map_err(|_| "refused"),
            json!({"action": "set"}),
        );
        outcome
    }

    pub(crate) fn delete_access_code(&self) -> Result<(), CoreError> {
        let outcome = self
            .secrets
            .delete(ACCESS_CODE_SECRET)
            .map_err(CoreError::from);
        self.audit(
            "access_code",
            outcome
                .as_ref()
                .map(|_| ())
                .map_err(|_| "the secret store refused"),
            json!({"action": "delete"}),
        );
        outcome
    }

    /// How the certificate is checked for `address`, without connecting.
    fn trust(&self, address: &PrinterLanAddress) -> Result<(Trust, &'static str), CoreError> {
        if let Some(file) = self.ca_file()
            && std::fs::symlink_metadata(&file).is_ok()
        {
            // A file that is there must be usable: no quiet fall back to a pin.
            let issuers = Issuers::bambu_lab_from_file(&file)
                .ok_or_else(|| lan_error(&LanError::NoIssuers(file.display().to_string())))?;
            return Ok((Trust::Authorities(issuers), "ca_file"));
        }
        match self.pin_for(address)? {
            Some(pin) => Ok((Trust::Pinned(pin.sha256), "pinned")),
            None => Err(CoreError::NotConfigured(format!(
                "the printer's certificate has not been confirmed yet for {} (serial {}): take \
                 a first look at it, check it and confirm it; or put Bambu Lab's certificate \
                 authorities in {}. Nothing was connected to",
                address.ip,
                address.serial,
                self.ca_file()
                    .map_or_else(|| CA_FILE_NAME.to_owned(), |f| f.display().to_string())
            ))),
        }
    }

    pub(crate) fn setup(&self) -> Result<PrinterLanSetup, CoreError> {
        let address = self.address()?;
        let ca_present = self
            .ca_file()
            .is_some_and(|file| std::fs::symlink_metadata(file).is_ok());
        let pin = match &address {
            Some(address) => self.pin_for(address)?,
            None => None,
        };
        let trust = if ca_present {
            "ca_file"
        } else if pin.is_some() {
            "pinned"
        } else {
            "unconfirmed"
        };
        Ok(PrinterLanSetup {
            trust: trust.to_owned(),
            ca_file: self.ca_file(),
            pin,
            linked: address.is_some()
                && matches!(self.access_code_source(), "environment" | "secret_store")
                && trust != "unconfirmed",
            address,
            access_code: self.access_code_source().to_owned(),
            access_code_store: self.secrets.kind(),
            watching: lock(&self.watch).as_ref().is_some_and(Watch::running),
            link: lock(&self.link).clone(),
        })
    }

    /// A first look at the certificate of the configured printer: a TLS handshake, closed
    /// at once; nothing is sent. The result is kept for [`LanService::confirm`].
    pub(crate) fn probe(&self, profile: &PrinterProfile) -> Result<PrinterCertificate, CoreError> {
        let address = self.address()?.ok_or_else(not_set_up)?;
        let (ip, serial) = address.parsed()?;
        let target = ListenTarget::new(ip, serial, profile).map_err(|e| lan_error(&e))?;
        let seen = probe_certificate(&target);
        let detail = json!({"ip": address.ip, "serial": address.serial});
        let seen = match seen {
            Ok(seen) => seen,
            Err(error) => {
                self.audit("certificate_seen", Err(&error.to_string()), detail);
                return Err(lan_error(&error));
            }
        };
        let certificate = PrinterCertificate {
            ip: address.ip.clone(),
            serial: address.serial.clone(),
            sha256: seen.sha256,
            subject: seen.subject,
            issuer: seen.issuer,
            note: SUBJECT_NOTE.to_owned(),
        };
        self.audit(
            "certificate_seen",
            Ok(()),
            json!({"ip": address.ip, "serial": address.serial, "sha256": certificate.sha256}),
        );
        *lock(&self.probed) = Some(certificate.clone());
        Ok(certificate)
    }

    /// Stores the pin for the certificate the last first look returned, when `sha256` is
    /// its fingerprint and the address and serial are still the ones it was taken for. The
    /// only way a pin is stored.
    pub(crate) fn confirm(&self, sha256: &str) -> Result<CertificatePin, CoreError> {
        let address = self.address()?.ok_or_else(not_set_up)?;
        let wanted = sha256.trim().to_ascii_lowercase();
        let probed = lock(&self.probed).clone();
        let Some(probed) = probed.filter(|seen| {
            seen.ip == address.ip && seen.serial == address.serial && seen.sha256 == wanted
        }) else {
            self.audit(
                "certificate_confirmed",
                Err("not the certificate of the last first look"),
                json!({"ip": address.ip, "serial": address.serial}),
            );
            return Err(CoreError::InvalidInput(
                "this is not the fingerprint of the certificate Hotend last showed for this \
                 printer; take a first look again and confirm what it shows. Nothing was \
                 stored"
                    .to_owned(),
            ));
        };
        let pin = CertificatePin {
            ip: probed.ip,
            serial: probed.serial,
            sha256: probed.sha256,
            subject: probed.subject,
            confirmed_at_ms: now_ms(),
        };
        self.store.set_setting(PIN_KEY, &json!(pin))?;
        *lock(&self.probed) = None;
        self.audit(
            "certificate_confirmed",
            Ok(()),
            json!({"ip": pin.ip, "serial": pin.serial, "sha256": pin.sha256}),
        );
        Ok(pin)
    }

    pub(crate) fn forget_pin(&self) -> Result<(), CoreError> {
        self.store.set_setting(PIN_KEY, &Value::Null)?;
        self.audit("certificate_forgotten", Ok(()), json!({}));
        Ok(())
    }

    /// Opens a session with the configured printer: address, certificate check and access
    /// code are settled before anything is connected to. Test builds only; the core uses
    /// [`LanService::listen_classified`].
    #[cfg(test)]
    fn listen(&self, profile: &PrinterProfile) -> Result<StatusListener, CoreError> {
        self.listen_classified(profile, true)
            .map_err(|failed| failed.error)
    }

    /// Opens a session with the configured printer: address, certificate check and access
    /// code are settled before anything is connected to. A failure says its kind, for the
    /// supervisor. Each opened session is audited; a failed one only with `audit_failure`
    /// (the supervisor audits its failures as streaks).
    fn listen_classified(
        &self,
        profile: &PrinterProfile,
        audit_failure: bool,
    ) -> Result<StatusListener, LinkError> {
        let address = self
            .address()
            .and_then(|address| address.ok_or_else(not_set_up))
            .map_err(LinkError::setup)?;
        let (ip, serial) = address.parsed().map_err(LinkError::setup)?;
        let (trust, mode) = self.trust(&address).map_err(|error| LinkError {
            failure: LinkFailure::Certificate,
            error,
        })?;
        let code = self.access_code().map_err(LinkError::setup)?;
        let target = ListenTarget::new(ip, serial, profile).map_err(|e| LinkError {
            failure: failure_of(&e),
            error: lan_error(&e),
        })?;
        let detail = json!({"ip": address.ip, "serial": address.serial, "trust": mode});
        match StatusListener::connect(
            target,
            trust,
            code,
            profile.clone(),
            ListenOptions::default(),
        ) {
            Ok(listener) => {
                self.audit("session_open", Ok(()), detail);
                Ok(listener)
            }
            Err(error) => {
                if audit_failure {
                    self.audit("session_open", Err(&error.to_string()), detail);
                }
                Err(LinkError {
                    failure: failure_of(&error),
                    error: lan_error(&error),
                })
            }
        }
    }

    /// Reads the status once: connects, waits up to `wait` for a report, and ends the
    /// session. While the core follows the printer, the latest status is returned instead
    /// (a printer serves few clients at once).
    pub(crate) fn read(
        &self,
        profile: &PrinterProfile,
        mut follower: Follower,
        wait: Duration,
    ) -> Result<LanPrinterStatus, CoreError> {
        if lock(&self.watch).as_ref().is_some_and(Watch::running)
            && let Some(latest) = lock(&self.latest).clone()
        {
            return Ok(latest);
        }
        // One attempt only; a refused code may be a one-off, so the words say to try again.
        let listener = self.listen_classified(profile, true).map_err(|failed| {
            if failed.failure == LinkFailure::Refused {
                CoreError::NotConfigured(format!("{}, or run it once more", failed.error))
            } else {
                failed.error
            }
        })?;
        let state = listener.wait_for_update(0, wait.min(Duration::from_secs(120)));
        let view = follower.observe(&state.status, state.connected, state.ended.clone());
        drop(listener);
        Ok(view)
    }

    /// Follows the printer until [`LanService::stop`], supervised: every report is matched
    /// and reported, and a dropped or failed session is tried again (module guarantees).
    ///
    /// What only the person can change (address, certificate check, access code) is checked
    /// before anything is connected to and refused here; the connection itself is made by
    /// the supervisor. One lock is held from the check to the store: of two starts at the
    /// same time one starts and the other is refused as already running.
    pub(crate) fn start(
        self: &Arc<Self>,
        profile: &PrinterProfile,
        follower: Follower,
    ) -> Result<(), CoreError> {
        let mut watch = lock(&self.watch);
        clear_ended(&mut watch)?;
        let address = self.address()?.ok_or_else(not_set_up)?;
        address.parsed()?;
        self.trust(&address)?;
        drop(self.access_code()?);
        let connector = LiveConnector {
            lan: Arc::downgrade(self),
            profile: profile.clone(),
        };
        *watch = Some(self.spawn_supervisor(Box::new(connector), follower, 1));
        Ok(())
    }

    /// [`LanService::start`] with a scripted connector and the pauses divided by `divisor`.
    /// Test builds only.
    #[cfg(test)]
    pub(crate) fn start_supervised_with(
        &self,
        connector: Box<dyn Connector>,
        follower: Follower,
        divisor: u64,
    ) -> Result<(), CoreError> {
        let mut watch = lock(&self.watch);
        clear_ended(&mut watch)?;
        *watch = Some(self.spawn_supervisor(connector, follower, divisor));
        Ok(())
    }

    /// Starts the supervisor thread: connects, follows, and after a drop or a failure tries
    /// again by the rules of the module guarantees, until stopped or a failure that only the
    /// person can mend. The caller holds the watch lock and stores the result under it.
    fn spawn_supervisor(
        &self,
        mut connector: Box<dyn Connector>,
        mut follower: Follower,
        divisor: u64,
    ) -> Watch {
        let stop = Arc::new(AtomicBool::new(false));
        let why = Arc::new(Mutex::new(STOPPED_BY_PERSON));
        let latest = Arc::clone(&self.latest);
        let link = Arc::clone(&self.link);
        let store = Arc::clone(&self.store);
        let thread = {
            let stop = Arc::clone(&stop);
            let why = Arc::clone(&why);
            std::thread::spawn(move || {
                let mut attempt = 0;
                // Refusals in a row: any attempt that is not a refusal ends the run.
                let mut refused = 0;
                let mut streak = Streak::default();
                tell(&link, &follower, "connecting", None, None);
                loop {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let wait_s = match connector.connect() {
                        Ok(source) => {
                            refused = 0;
                            streak.end(&store, "connected");
                            tell(&link, &follower, "connected", None, None);
                            match run_session(source, &mut follower, &latest, &stop, &store) {
                                SessionEnd::Stopped => break,
                                SessionEnd::Ended { why, reported } => {
                                    if reported {
                                        attempt = 0;
                                    }
                                    let wait = retry_after_s(attempt);
                                    attempt += 1;
                                    tell(&link, &follower, "not_connected", Some(&why), Some(wait));
                                    wait
                                }
                            }
                        }
                        Err(LinkError {
                            failure: LinkFailure::Refused,
                            error,
                        }) => {
                            refused += 1;
                            let why = error.to_string();
                            streak.failed(&store, &why);
                            if refused >= 2 {
                                streak.end(&store, "stopped");
                                tell(&link, &follower, "stopped", Some(REFUSED_TWICE), None);
                                return;
                            }
                            tell(
                                &link,
                                &follower,
                                "not_connected",
                                Some(&why),
                                Some(REFUSED_RETRY_S),
                            );
                            REFUSED_RETRY_S
                        }
                        Err(LinkError {
                            failure: LinkFailure::Certificate | LinkFailure::Setup,
                            error,
                        }) => {
                            let why = error.to_string();
                            streak.failed(&store, &why);
                            streak.end(&store, "stopped");
                            tell(&link, &follower, "stopped", Some(&why), None);
                            return;
                        }
                        Err(LinkError { error, .. }) => {
                            refused = 0;
                            let wait = retry_after_s(attempt);
                            attempt += 1;
                            let why = error.to_string();
                            streak.failed(&store, &why);
                            tell(&link, &follower, "not_connected", Some(&why), Some(wait));
                            wait
                        }
                    };
                    let wait = Duration::from_millis(wait_s * 1000 / divisor.max(1));
                    if !pause(&stop, wait) {
                        break;
                    }
                }
                streak.end(&store, "stopped");
                let why = *lock(&why);
                tell(&link, &follower, "stopped", Some(why), None);
            })
        };
        Watch { stop, why, thread }
    }

    /// Follows `source` until [`LanService::stop`] or until it ends; refused as already
    /// running while a session runs, under the same single lock as [`LanService::start`].
    /// Test builds only: scripted sources stand in for the printer.
    #[cfg(test)]
    pub(crate) fn start_with(
        &self,
        source: Box<dyn StatusSource>,
        follower: Follower,
    ) -> Result<(), CoreError> {
        let mut watch = lock(&self.watch);
        clear_ended(&mut watch)?;
        *watch = Some(self.spawn_watch(source, follower));
        Ok(())
    }

    /// Starts the thread that follows `source`. The caller holds the watch lock and stores
    /// the result under it.
    #[cfg(test)]
    fn spawn_watch(&self, source: Box<dyn StatusSource>, mut follower: Follower) -> Watch {
        let stop = Arc::new(AtomicBool::new(false));
        let latest = Arc::clone(&self.latest);
        let store = Arc::clone(&self.store);
        let thread = {
            let stop = Arc::clone(&stop);
            std::thread::spawn(move || {
                run_session(source, &mut follower, &latest, &stop, &store);
            })
        };
        Watch {
            stop,
            why: Arc::new(Mutex::new(STOPPED_BY_PERSON)),
            thread,
        }
    }

    /// Stops following; returns whether a session was running. Waits for it to end.
    pub(crate) fn stop(&self) -> bool {
        self.stop_because(STOPPED_BY_PERSON)
    }

    /// Stops the listener, saying `why` as its last word.
    fn stop_because(&self, why: &'static str) -> bool {
        let Some(watch) = lock(&self.watch).take() else {
            return false;
        };
        *lock(&watch.why) = why;
        watch.stop.store(true, Ordering::SeqCst);
        let _ = watch.thread.join();
        true
    }

    /// The latest status of the session, while one runs or after it ended.
    pub(crate) fn latest(&self) -> Option<LanPrinterStatus> {
        lock(&self.latest).clone()
    }
}

/// Runs blocking work (sockets, the keychain, a thread join) off the async runtime.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, CoreError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| CoreError::Setup(format!("a printer status task failed: {error}")))?
}

/// Stores `code` in `secrets` as the access code, after checking it is one. The text is
/// never repeated in an error.
pub(crate) fn store_access_code(secrets: &dyn SecretStore, code: String) -> Result<(), CoreError> {
    let secret = Secret::new(code);
    if AccessCode::new(secret.expose().to_owned()).is_err() {
        return Err(CoreError::InvalidInput(
            "an access code is 6 to 32 letters and digits, as shown on the printer's screen; \
             nothing was stored"
                .to_owned(),
        ));
    }
    Ok(secrets.set(ACCESS_CODE_SECRET, secret)?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::collections::VecDeque;

    use super::*;
    use crate::core::{Core, CoreConfig, SecretBackend};
    use crate::printing::{
        CoreEvent, MatchedBy, PrintEvent, PrintJobDetail, PrinterEnded, SuggestedOutcome,
    };
    use crate::runtime::PythonRuntime;
    use crate::secrets::MemorySecretStore;
    use crate::store::{NewVersion, SliceRecord, VersionStatus};

    /// Stands in for an access code in these tests only.
    const CODE: &str = "s3cr3tc0de42";
    const SERIAL: &str = "20P0TEST00000003";

    fn profile() -> PrinterProfile {
        crate::profiles::printer_layer_profile(crate::profiles::DEFAULT_PRINTER_ID).unwrap()
    }

    fn service(dir: &Path) -> LanService {
        let data = crate::paths::DataDir::resolve(Some(&dir.join("data"))).unwrap();
        let store = Arc::new(Store::open(&data.db_path()).unwrap());
        let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::default());
        let mut lan = LanService::new(store, secrets, Some(dir.join("config")));
        // The process's own environment is never read by these tests.
        lan.set_env_for_tests(|_| None);
        lan
    }

    #[test]
    fn the_address_is_a_private_ipv4_address_and_the_serial_is_checked() {
        let address = PrinterLanAddress::new(" 192.168.1.50 ", "20p0test00000003").unwrap();
        assert_eq!(
            address,
            PrinterLanAddress {
                ip: "192.168.1.50".into(),
                serial: SERIAL.into()
            }
        );
        for (ip, serial) in [
            ("8.8.8.8", SERIAL),
            ("printer.local", SERIAL),
            ("127.0.0.1", SERIAL),
            ("10.0.0.2:8883", SERIAL),
            ("::1", SERIAL),
            ("192.168.1.50", "short"),
            ("192.168.1.50", "has space 1234"),
        ] {
            let error = PrinterLanAddress::new(ip, serial).unwrap_err();
            assert!(!error.contains("printer.local") && !error.contains("has space"));
        }
        // Not part of the settings document, which the window writes whole.
        let settings = serde_json::to_string(&crate::Settings::default()).unwrap();
        assert!(!settings.contains("printer_lan"));
    }

    #[test]
    fn the_access_code_comes_from_the_environment_or_the_store_and_is_never_shown() {
        let dir = tempfile::tempdir().unwrap();
        let mut lan = service(dir.path());
        assert_eq!(lan.access_code_source(), "missing");
        let missing = lan.access_code().unwrap_err().to_string();
        assert!(missing.contains(ACCESS_CODE_ENV), "{missing}");
        let refused = lan.set_access_code("not a code!".into()).unwrap_err();
        assert!(!refused.to_string().contains("not a code"));
        lan.set_access_code(CODE.into()).unwrap();
        assert_eq!(lan.access_code_source(), "secret_store");
        let code = lan.access_code().unwrap();
        assert!(!format!("{code:?}").contains(CODE));

        lan.set_env_for_tests(|name| (name == ACCESS_CODE_ENV).then(|| "envc0de123".to_owned()));
        assert_eq!(lan.access_code_source(), "environment");
        lan.set_env_for_tests(|name| (name == ACCESS_CODE_ENV).then(|| "bad code!".to_owned()));
        let error = lan.access_code().unwrap_err().to_string();
        assert!(!error.contains("bad code"), "{error}");

        lan.set_address("192.168.1.50", SERIAL).unwrap();
        // Nothing the core keeps or shows holds the code.
        let audit = serde_json::to_string(&lan.store.list_audit(None, 100).unwrap()).unwrap();
        assert!(
            audit.contains("access_code") && !audit.contains(CODE),
            "{audit}"
        );
        let setup = serde_json::to_string(&lan.setup().unwrap()).unwrap();
        assert!(!setup.contains(CODE), "{setup}");
        for key in [ADDRESS_KEY, PIN_KEY, crate::settings::SETTINGS_KEY] {
            let value = lan.store.setting(key).unwrap();
            assert!(!format!("{value:?}").contains(CODE));
        }
        lan.set_env_for_tests(|_| None);
        lan.delete_access_code().unwrap();
        assert_eq!(lan.access_code_source(), "missing");
    }

    #[cfg(unix)]
    #[test]
    fn a_code_stored_in_the_file_store_reaches_the_listener_and_says_where_it_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let data = crate::paths::DataDir::resolve(Some(&dir.path().join("data"))).unwrap();
        let store = Arc::new(Store::open(&data.db_path()).unwrap());
        let file = dir.path().join("config/hotend/secrets.json");
        let secrets: Arc<dyn SecretStore> =
            Arc::new(crate::secrets::FileSecretStore::at_with_env(&file, |_| {
                None
            }));
        let mut lan = LanService::new(store, secrets, Some(dir.path().join("config")));
        lan.set_env_for_tests(|_| None);
        assert_eq!(
            lan.setup().unwrap().access_code_store,
            SecretStoreKind::File
        );
        lan.set_access_code(CODE.into()).unwrap();
        assert_eq!(lan.access_code_source(), "secret_store");
        // What the listener would be given comes from the file, not the environment.
        let code = lan.access_code().unwrap();
        assert!(!format!("{code:?}").contains(CODE));
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .contains("printer-lan.access-code")
        );
        // The variable still wins when it is set.
        lan.set_env_for_tests(|name| (name == ACCESS_CODE_ENV).then(|| "envc0de123".to_owned()));
        assert_eq!(lan.access_code_source(), "environment");
        lan.set_env_for_tests(|_| None);
        lan.delete_access_code().unwrap();
        assert_eq!(lan.access_code_source(), "missing");
        // The read-only store says so before anything is typed.
        let data = crate::paths::DataDir::resolve(Some(&dir.path().join("data2"))).unwrap();
        let store = Arc::new(Store::open(&data.db_path()).unwrap());
        let env: Arc<dyn SecretStore> = Arc::new(crate::secrets::EnvSecretStore::default());
        let lan = LanService::new(store, env, Some(dir.path().join("config")));
        let setup = lan.setup().unwrap();
        assert_eq!(setup.access_code_store, SecretStoreKind::Environment);
        assert!(!setup.access_code_store.writable());
    }

    #[test]
    fn the_certificate_is_checked_by_the_ca_file_or_by_a_pin_the_person_confirmed() {
        let dir = tempfile::tempdir().unwrap();
        let lan = service(dir.path());
        // Nothing set up: refused before anything is connected to.
        assert!(matches!(
            lan.probe(&profile()),
            Err(CoreError::NotConfigured(_))
        ));
        let address = lan.set_address("192.168.1.50", SERIAL).unwrap();
        let error = lan.trust(&address).err().unwrap().to_string();
        assert!(
            error.contains("not been confirmed") && error.contains("Nothing was connected to"),
            "{error}"
        );
        assert_eq!(lan.setup().unwrap().trust, "unconfirmed");

        // A confirmation needs a first look, and exactly its fingerprint.
        assert!(matches!(
            lan.confirm(&"ab".repeat(32)),
            Err(CoreError::InvalidInput(_))
        ));
        let sha = "0f".repeat(32);
        *lock(&lan.probed) = Some(PrinterCertificate {
            ip: address.ip.clone(),
            serial: address.serial.clone(),
            sha256: sha.clone(),
            subject: format!("CN={SERIAL}"),
            issuer: "CN=Some CA".into(),
            note: SUBJECT_NOTE.into(),
        });
        assert!(lan.confirm(&"ab".repeat(32)).is_err());
        let pin = lan.confirm(&sha.to_uppercase()).unwrap();
        assert_eq!(pin.sha256, sha);
        assert!(matches!(
            lan.trust(&address).unwrap(),
            (Trust::Pinned(pinned), "pinned") if pinned == sha
        ));
        assert!(lan.confirm(&sha).is_err(), "a first look confirms once");

        // The pin holds for its address and serial only.
        let other = lan.set_address("192.168.1.51", SERIAL).unwrap();
        assert!(lan.trust(&other).is_err());
        assert_eq!(lan.setup().unwrap().trust, "unconfirmed");
        lan.set_address("192.168.1.50", SERIAL).unwrap();
        assert_eq!(lan.setup().unwrap().trust, "pinned");

        // A CA file that is there but holds no Bambu Lab authority is refused, not ignored.
        let config = dir.path().join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join(CA_FILE_NAME), "no certificate here").unwrap();
        let error = lan.trust(&address).err().unwrap().to_string();
        assert!(error.contains(CA_FILE_NAME), "{error}");
        assert_eq!(lan.setup().unwrap().trust, "ca_file");
        std::fs::remove_file(config.join(CA_FILE_NAME)).unwrap();

        // Pinned, but no access code: refused before connecting.
        let error = lan.listen(&profile()).unwrap_err().to_string();
        assert!(error.contains("access code"), "{error}");
        lan.forget_pin().unwrap();
        assert_eq!(lan.setup().unwrap().trust, "unconfirmed");
        let audit = lan.store.list_audit(None, 100).unwrap();
        assert!(
            audit
                .iter()
                .any(|row| row.name == "certificate_confirmed" && row.outcome == "ok")
        );
    }

    /// A printer that reports these statuses, one per wait, and then goes away.
    struct Scripted(VecDeque<PrinterStatus>, PrinterStatus);

    impl Scripted {
        /// Hand-written reports with the short field names of the printer's report topic,
        /// merged one after another as the listener merges them.
        fn new(reports: &[&str]) -> Self {
            let profile = profile();
            let mut status = PrinterStatus::default();
            let mut statuses = VecDeque::new();
            for report in reports {
                let message = hotend_printer::protocol::report::parse(report.as_bytes()).unwrap();
                status.apply(&message.print.unwrap(), &profile);
                statuses.push_back(status.clone());
            }
            Self(statuses, status)
        }
    }

    impl StatusSource for Scripted {
        fn wait(&mut self, _after: u64, _timeout: Duration) -> SourceUpdate {
            match self.0.pop_front() {
                Some(status) => SourceUpdate {
                    status,
                    connected: true,
                    ended: None,
                },
                None => SourceUpdate {
                    status: self.1.clone(),
                    connected: false,
                    ended: Some("the script ended".into()),
                },
            }
        }
    }

    /// One attempt of a scripted connector.
    enum Attempt {
        Fails(LinkFailure),
        Session(&'static [&'static str]),
        /// A session of these reports.
        Reports(Vec<String>),
        /// Waits for the test before the next attempt.
        Wait(std::sync::mpsc::Receiver<()>),
    }

    /// Connection attempts in order; past the script, an attempt fails as `then`.
    struct ScriptedConnector(VecDeque<Attempt>, LinkFailure);

    impl Connector for ScriptedConnector {
        fn connect(&mut self) -> Result<Box<dyn StatusSource>, LinkError> {
            let mut next = self.0.pop_front();
            while let Some(Attempt::Wait(go)) = &next {
                let _ = go.recv();
                next = self.0.pop_front();
            }
            let failure = match next {
                Some(Attempt::Session(reports)) => return Ok(Box::new(Scripted::new(reports))),
                Some(Attempt::Reports(reports)) => {
                    let reports: Vec<&str> = reports.iter().map(String::as_str).collect();
                    return Ok(Box::new(Scripted::new(&reports)));
                }
                Some(Attempt::Wait(_)) => unreachable!("waits are taken above"),
                Some(Attempt::Fails(failure)) => failure,
                None => self.1,
            };
            let error = match failure {
                LinkFailure::Refused => lan_error(&LanError::AccessCodeRefused),
                LinkFailure::Certificate => lan_error(&LanError::Certificate(
                    hotend_printer::lan::tls::CertificateProblem::Changed,
                )),
                _ => CoreError::NotConfigured("the printer cannot be reached (scripted)".into()),
            };
            Err(LinkError { failure, error })
        }
    }

    /// The link changes until the supervisor stopped.
    async fn links_until_stopped(
        events: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
    ) -> Vec<PrinterLink> {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(20), events.recv())
                .await
                .expect("the supervisor stops")
                .unwrap();
            if let CoreEvent::PrinterLink { link } = event {
                let last = link.state == "stopped";
                seen.push(link);
                if last {
                    return seen;
                }
            }
        }
    }

    /// The pauses of the `not_connected` changes, in seconds.
    fn pauses(links: &[PrinterLink]) -> Vec<u64> {
        links
            .iter()
            .filter(|link| link.state == "not_connected")
            .map(|link| link.retry_in_s.unwrap())
            .collect()
    }

    const REPORT: &str = r#"{"print": {"command": "push_status", "gcode_state": "IDLE"}}"#;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_supervisor_waits_longer_after_each_failure_and_stops_at_a_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let (lan, follower) = core.printer_watch_parts_for_tests();
        let mut events = core.events();
        let script = (0..7).map(|_| Attempt::Fails(LinkFailure::Other)).collect();
        lan.start_supervised_with(
            Box::new(ScriptedConnector(script, LinkFailure::Certificate)),
            follower,
            1000,
        )
        .unwrap();
        let links = links_until_stopped(&mut events).await;
        assert_eq!(links[0].state, "connecting");
        assert_eq!(pauses(&links), [5, 10, 20, 40, 80, 300, 300]);
        assert!(
            links
                .iter()
                .filter(|link| link.state == "not_connected")
                .all(|link| link.reason.as_deref()
                    == Some("the printer cannot be reached (scripted)"))
        );
        let last = links.last().unwrap();
        assert!(
            last.reason
                .as_deref()
                .unwrap()
                .contains("not the one this printer had when it was paired"),
            "{last:?}"
        );
        assert_eq!(last.retry_in_s, None);
        assert_eq!(lan.setup().unwrap().link.as_ref(), Some(last));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_session_with_a_report_starts_the_pauses_again_from_five_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let (lan, follower) = core.printer_watch_parts_for_tests();
        let mut events = core.events();
        let script = VecDeque::from([
            Attempt::Fails(LinkFailure::Other),
            Attempt::Fails(LinkFailure::Other),
            Attempt::Session(&[]),
            Attempt::Fails(LinkFailure::Other),
            Attempt::Session(&[REPORT]),
            Attempt::Fails(LinkFailure::Other),
        ]);
        lan.start_supervised_with(
            Box::new(ScriptedConnector(script, LinkFailure::Certificate)),
            follower,
            1000,
        )
        .unwrap();
        let links = links_until_stopped(&mut events).await;
        assert_eq!(pauses(&links), [5, 10, 20, 40, 5, 10]);
        assert_eq!(
            links
                .iter()
                .filter(|link| link.state == "connected")
                .count(),
            2
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_code_is_tried_once_more_and_a_second_refusal_in_a_row_stops() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let mut events = core.events();

        let (lan, follower) = core.printer_watch_parts_for_tests();
        let script = VecDeque::from([Attempt::Fails(LinkFailure::Refused)]);
        lan.start_supervised_with(
            Box::new(ScriptedConnector(script, LinkFailure::Refused)),
            follower,
            1000,
        )
        .unwrap();
        let links = links_until_stopped(&mut events).await;
        assert_eq!(pauses(&links), [REFUSED_RETRY_S]);
        assert!(
            links[1]
                .reason
                .as_deref()
                .unwrap()
                .contains("did not accept the access code")
        );
        assert_eq!(links.last().unwrap().reason.as_deref(), Some(REFUSED_TWICE));

        // A refusal, a good session, a refusal: not two in a row, so it goes on.
        lan.stop();
        let (lan, follower) = core.printer_watch_parts_for_tests();
        let script = VecDeque::from([
            Attempt::Fails(LinkFailure::Refused),
            Attempt::Session(&[REPORT]),
            Attempt::Fails(LinkFailure::Refused),
        ]);
        lan.start_supervised_with(
            Box::new(ScriptedConnector(script, LinkFailure::Certificate)),
            follower,
            1000,
        )
        .unwrap();
        let links = links_until_stopped(&mut events).await;
        assert_eq!(pauses(&links), [REFUSED_RETRY_S, 5, REFUSED_RETRY_S]);
        assert!(
            links
                .last()
                .unwrap()
                .reason
                .as_deref()
                .unwrap()
                .contains("paired")
        );

        // A refusal, a printer that cannot be reached, a refusal: not in a row either.
        lan.stop();
        let (lan, follower) = core.printer_watch_parts_for_tests();
        let script = VecDeque::from([
            Attempt::Fails(LinkFailure::Refused),
            Attempt::Fails(LinkFailure::Other),
            Attempt::Fails(LinkFailure::Refused),
        ]);
        lan.start_supervised_with(
            Box::new(ScriptedConnector(script, LinkFailure::Certificate)),
            follower,
            1000,
        )
        .unwrap();
        let links = links_until_stopped(&mut events).await;
        assert_eq!(pauses(&links), [REFUSED_RETRY_S, 5, REFUSED_RETRY_S]);
        assert_ne!(links.last().unwrap().reason.as_deref(), Some(REFUSED_TWICE));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failed_attempts_are_audited_once_when_a_run_starts_and_once_when_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let mut events = core.events();
        let (lan, follower) = core.printer_watch_parts_for_tests();
        let script = VecDeque::from([
            Attempt::Fails(LinkFailure::Other),
            Attempt::Fails(LinkFailure::Other),
            Attempt::Fails(LinkFailure::Other),
            Attempt::Session(&[REPORT]),
        ]);
        lan.start_supervised_with(
            Box::new(ScriptedConnector(script, LinkFailure::Certificate)),
            follower,
            1000,
        )
        .unwrap();
        links_until_stopped(&mut events).await;
        let mut rows = lan.store.list_audit(None, 100).unwrap();
        rows.reverse();
        let rows: Vec<(String, String, Value)> = rows
            .into_iter()
            .filter(|row| row.kind == "printer_lan")
            .map(|row| (row.name, row.outcome, row.detail))
            .collect();
        let names: Vec<&str> = rows.iter().map(|row| row.0.as_str()).collect();
        assert_eq!(
            names,
            [
                "link_failing",
                "link_failing_ended",
                "session_end",
                "link_failing",
                "link_failing_ended",
            ]
        );
        assert_eq!(rows[0].1, "failed");
        assert!(
            rows[0].2["error"]
                .as_str()
                .unwrap()
                .contains("cannot be reached")
        );
        assert_eq!(rows[1].2, json!({"attempts": 3, "ended": "connected"}));
        assert!(rows[3].2["error"].as_str().unwrap().contains("paired"));
        assert_eq!(rows[4].2, json!({"attempts": 1, "ended": "stopped"}));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stop_ends_the_supervisor_between_attempts_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let (lan, follower) = core.printer_watch_parts_for_tests();
        let mut events = core.events();
        lan.start_supervised_with(
            Box::new(ScriptedConnector(VecDeque::new(), LinkFailure::Other)),
            follower,
            1,
        )
        .unwrap();
        // The first failure: a 5 second pause, cut short by Stop.
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(&event, CoreEvent::PrinterLink { link } if link.state == "not_connected") {
                break;
            }
        }
        // Stop during the pause: the next change is the stop, with no attempt before it.
        assert!(lan.stop());
        let after = links_until_stopped(&mut events).await;
        assert_eq!(after.len(), 1, "{after:?}");
        assert_eq!(after[0].reason.as_deref(), Some(STOPPED_BY_PERSON));
        let link = lan.setup().unwrap().link.unwrap();
        assert_eq!(
            (link.state.as_str(), link.reason.as_deref()),
            ("stopped", Some(STOPPED_BY_PERSON))
        );
        assert!(!lan.setup().unwrap().watching);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn saving_another_address_stops_the_listener_and_the_same_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        let (lan, follower) = core.printer_watch_parts_for_tests();
        let mut events = core.events();
        lan.start_supervised_with(
            Box::new(ScriptedConnector(VecDeque::new(), LinkFailure::Other)),
            follower,
            1,
        )
        .unwrap();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(&event, CoreEvent::PrinterLink { link } if link.state == "not_connected") {
                break;
            }
        }
        // The same pair again: it goes on listening.
        assert!(
            core.printer_lan_set("192.168.1.50", SERIAL)
                .await
                .unwrap()
                .watching
        );
        // Another pair: the listener stops first, and says why; the new pair is not linked
        // (no certificate confirmed for it), so nothing starts it again.
        let setup = core.printer_lan_set("192.168.1.51", SERIAL).await.unwrap();
        assert!(!setup.watching && !setup.linked);
        let after = links_until_stopped(&mut events).await;
        assert_eq!(after.len(), 1, "{after:?}");
        assert_eq!(after[0].reason.as_deref(), Some(ADDRESS_CHANGED));
        assert_eq!(setup.link.unwrap().reason.as_deref(), Some(ADDRESS_CHANGED));
    }

    #[test]
    fn a_printer_is_linked_with_an_address_a_code_and_a_way_to_check_its_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let lan = service(dir.path());
        assert!(!lan.setup().unwrap().linked);
        lan.set_address("192.168.1.50", SERIAL).unwrap();
        lan.set_access_code(CODE.into()).unwrap();
        assert!(
            !lan.setup().unwrap().linked,
            "no pin and no authorities file"
        );
        let pin = CertificatePin {
            ip: "192.168.1.50".into(),
            serial: SERIAL.into(),
            sha256: "ab".repeat(32),
            subject: format!("CN={SERIAL}"),
            confirmed_at_ms: 1,
        };
        lan.store.set_setting(PIN_KEY, &json!(pin)).unwrap();
        assert!(lan.setup().unwrap().linked);
        lan.delete_access_code().unwrap();
        assert!(!lan.setup().unwrap().linked, "no access code");
        // The watch view checks the link on every call without reading the code.
        assert!(lan.still_link().is_ok());
        assert!(
            lan.still_inputs()
                .is_err_and(|e| e.contains("no access code"))
        );
        lan.set_access_code(CODE.into()).unwrap();
        lan.set_address("192.168.1.51", SERIAL).unwrap();
        assert!(
            !lan.setup().unwrap().linked,
            "the pin is for another address"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn start_refuses_what_only_the_person_can_mend_before_connecting() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let error = core.printer_watch_start().await.unwrap_err().to_string();
        assert!(error.contains("no printer address"), "{error}");
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        core.printer_lan_key_set(CODE.into()).await.unwrap();
        let error = core.printer_watch_start().await.unwrap_err().to_string();
        assert!(error.contains("Nothing was connected to"), "{error}");
        assert!(!core.printer_lan_get().await.unwrap().watching);
    }

    /// A printer that stays connected and silent until the session is stopped.
    struct Silent;

    impl StatusSource for Silent {
        fn wait(&mut self, _after: u64, timeout: Duration) -> SourceUpdate {
            std::thread::sleep(timeout.min(Duration::from_millis(20)));
            SourceUpdate {
                connected: true,
                ..SourceUpdate::default()
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn of_starts_at_the_same_time_one_runs_and_the_others_are_refused_as_already_running() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let outcomes: Vec<Result<(), CoreError>> = std::thread::scope(|scope| {
            let starts: Vec<_> = (0..8)
                .map(|_| {
                    let (lan, follower) = core.printer_watch_parts_for_tests();
                    scope.spawn(move || lan.start_with(Box::new(Silent), follower))
                })
                .collect();
            starts
                .into_iter()
                .map(|start| start.join().unwrap())
                .collect()
        });
        assert_eq!(outcomes.iter().filter(|outcome| outcome.is_ok()).count(), 1);
        for refused in outcomes.iter().filter_map(|outcome| outcome.as_ref().err()) {
            assert!(
                refused.to_string().starts_with("already running"),
                "{refused}"
            );
        }
        let (lan, follower) = core.printer_watch_parts_for_tests();
        assert!(lan.start_with(Box::new(Silent), follower).is_err());
        assert!(lan.stop(), "the one session was running");
        assert!(!lan.stop());
        let (lan, follower) = core.printer_watch_parts_for_tests();
        lan.start_with(Box::new(Silent), follower).unwrap();
        assert!(lan.stop());
    }

    /// A job handed off to Bambu Connect whose placed file is `path`.
    fn handed_off_job(core: &Core, path: &str, version: u32) -> String {
        handed_off_job_with_layers(core, path, version, None)
    }

    /// A job handed off to Bambu Connect, its checked file having `layers` layers.
    fn handed_off_job_with_layers(
        core: &Core,
        path: &str,
        version: u32,
        layers: Option<u32>,
    ) -> String {
        let store = core.store_for_tests();
        let data = crate::paths::DataDir::resolve(Some(core.data_dir())).unwrap();
        let project = match store.list_projects().unwrap().into_iter().next() {
            Some(project) => project,
            None => store.create_project("Box").unwrap(),
        };
        let staged = data.jobs_dir().join(format!("staged-{version}"));
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("model.py"), "x").unwrap();
        store
            .create_version(
                &data,
                &project.id,
                &project.id,
                &staged,
                NewVersion {
                    parent: None,
                    origin: "write_model_code".into(),
                    note: "v".into(),
                    status: VersionStatus::Ok,
                    code_sha256: "00".into(),
                    params: std::collections::BTreeMap::new(),
                },
            )
            .unwrap();
        let record = SliceRecord {
            project_id: project.id.clone(),
            version,
            profile_hash: "abc".into(),
            profile: "0.20mm".into(),
            summary: json!({"time_s": 60}),
            job: json!({"plate": 1}),
            created_at_ms: 1,
        };
        store.put_slice(&record).unwrap();
        let job = store.create_pending_print(&record, "ff", "note").unwrap();
        let detail = PrintJobDetail {
            message: Some("saved to the hand-off folder".into()),
            path: Some(path.into()),
            link: Some("bambu-connect://import-file?path=x".into()),
            layers,
            ..PrintJobDetail::default()
        };
        store
            .update_print_job(
                &job.id,
                &["pending"],
                "handed_off",
                Some("bambu_connect"),
                &json!(detail),
            )
            .unwrap();
        job.id
    }

    /// Every event until a `Printer` event says the session ended.
    async fn until_ended(
        events: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
    ) -> Vec<CoreEvent> {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the session ends")
                .unwrap();
            let last = matches!(&event, CoreEvent::Printer { status } if status.ended.is_some());
            seen.push(event);
            if last {
                return seen;
            }
        }
    }

    async fn core(dir: &Path) -> Core {
        Core::open(CoreConfig {
            data_dir: Some(dir.join("data")),
            secrets: SecretBackend::Custom(Arc::new(MemorySecretStore::default())),
            runtime: Some(PythonRuntime {
                python: dir.join("no-python"),
                read_only: Vec::new(),
            }),
            config_dir: Some(dir.join("config")),
            ..CoreConfig::default()
        })
        .await
        .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_handed_off_job_is_followed_by_its_name_and_other_prints_are_not_claimed() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        core.printer_lan_key_set(CODE.into()).await.unwrap();
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        let path = "/mnt/d/Models/Hotend/Box-v3-0123abcd.gcode.3mf";
        let job_id = handed_off_job(&core, path, 1);
        let mut events = core.events();

        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING", "stg_cur": 0,
                "subtask_name": "Box-v3-0123abcd", "mc_percent": 40, "mc_remaining_time": 25,
                "layer_num": 10, "total_layer_num": 50, "a_new_field": [1, 2]}}"#,
            r#"{"print": {"command": "push_status", "bed_temper": 55, "chamber_temper": 31}}"#,
            r#"{"print": {"command": "push_status", "gcode_state": "FINISH", "mc_percent": 100,
                "mc_remaining_time": 0}}"#,
        ])))
        .unwrap();
        let seen = until_ended(&mut events).await;

        let printer: Vec<&LanPrinterStatus> = seen
            .iter()
            .filter_map(|event| match event {
                CoreEvent::Printer { status } => Some(&**status),
                _ => None,
            })
            .collect();
        assert_eq!(printer.len(), 4, "three reports and the end");
        assert!(
            printer
                .iter()
                .all(|s| s.job_id.as_deref() == Some(job_id.as_str()))
        );
        let running = printer[0];
        assert_eq!(running.state.phase, "printing");
        assert_eq!(
            (running.state.layer, running.state.total_layers),
            (Some(10), Some(50))
        );
        assert_eq!(running.state.progress_percent, Some(40));
        assert_eq!(running.state.remaining_minutes, Some(25));
        assert_eq!(running.matched_name.as_deref(), Some("Box-v3-0123abcd"));
        assert_eq!(running.matched_by, Some(MatchedBy::File));
        assert_eq!(printer[1].bed.current_c, Some(55.0));
        assert_eq!(printer[1].chamber.current_c, Some(31.0));
        assert_eq!(
            printer[1].state.progress_percent,
            Some(40),
            "a partial report keeps the rest"
        );
        assert_eq!(printer[2].state.phase, "finished");
        assert!(!printer[3].connected);

        let job_events: Vec<&PrintEvent> = seen
            .iter()
            .filter_map(|event| match event {
                CoreEvent::Print {
                    job_id: id,
                    simulated,
                    event,
                    ..
                } if *id == job_id => {
                    assert!(!simulated);
                    Some(event)
                }
                _ => None,
            })
            .collect();
        assert!(
            job_events
                .iter()
                .any(|e| matches!(e, PrintEvent::Status { job } if job.status == "handed_off"))
        );
        assert!(
            job_events
                .iter()
                .any(|e| matches!(e, PrintEvent::Phase { phase, .. } if phase == "printing"))
        );
        assert!(
            job_events
                .iter()
                .any(|e| matches!(e, PrintEvent::Progress { percent: 40, .. }))
        );
        assert!(
            job_events
                .iter()
                .any(|e| matches!(e, PrintEvent::Phase { phase, .. } if phase == "finished"))
        );

        let job = core.print_status(&job_id).await.unwrap();
        assert_eq!(
            job.status, "handed_off",
            "Hotend did not start it: the status stays"
        );
        assert_eq!(job.detail.phase.as_deref(), Some("finished"));
        let message = job.detail.message.clone().unwrap();
        assert!(
            message.contains("the printer reports this job finished")
                && message.contains("followed from the printer's own status reports"),
            "{message}"
        );
        assert_eq!(
            job.detail.path.as_deref(),
            Some(Path::new(path)),
            "the hand-off detail stays"
        );
        assert!(job.detail.link.is_some());
        // observe broadcasts the final event before run_session stores it as the latest
        // status. Join the scripted watcher before reading the stored status.
        core.printer_watch_stop().await;
        assert!(core.printer_watch_latest().unwrap().ended.is_some());
        // The end is kept once, with how the job was matched; nothing is suggested for a
        // finished job, and a Status event said the job changed.
        let end = job.detail.printer_end.clone().unwrap();
        assert_eq!(
            (end.ended, end.words.as_deref(), end.suggested, end.matched),
            (PrinterEnded::Finished, None, None, MatchedBy::File)
        );
        assert!(end.at_ms > 0);
        assert!(job_events.iter().any(|e| matches!(
            e,
            PrintEvent::Status { job } if job.detail.printer_end.as_ref() == Some(&end)
        )));
        // A later session that sees the printer still showing the finished job does not
        // move the end.
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "FINISH",
                "subtask_name": "Box-v3-0123abcd", "mc_percent": 100}}"#,
        ])))
        .unwrap();
        until_ended(&mut events).await;
        assert_eq!(
            core.print_status(&job_id).await.unwrap().detail.printer_end,
            Some(end)
        );

        // Another print on the printer: shown as the printer's status, claimed by nobody.
        let before = core.print_status(&job_id).await.unwrap();
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "someone-elses-print", "mc_percent": 5}}"#,
        ])))
        .unwrap();
        let seen = until_ended(&mut events).await;
        for event in &seen {
            match event {
                CoreEvent::Printer { status } => assert_eq!(status.job_id, None),
                CoreEvent::Print { .. } => panic!("no job event for a print that is not ours"),
                CoreEvent::Run { .. }
                | CoreEvent::PrinterLink { .. }
                | CoreEvent::VersionFiles { .. }
                | CoreEvent::ReviewCycle { .. } => {}
            }
        }
        assert_eq!(core.print_status(&job_id).await.unwrap(), before);

        // The name is compared exactly, case included, and `subtask_name` when given is the
        // only name looked at (the file it prints is no second chance).
        for report in [
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "BOX-V3-0123ABCD", "mc_percent": 6}}"#,
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "someone-elses-print",
                "gcode_file": "/data/Box-v3-0123abcd.gcode.3mf", "mc_percent": 6}}"#,
        ] {
            core.printer_watch_source_for_tests(Box::new(Scripted::new(&[report])))
                .unwrap();
            for event in until_ended(&mut events).await {
                match event {
                    CoreEvent::Printer { status } => assert_eq!(status.job_id, None),
                    CoreEvent::Print { .. } => panic!("no job event for another name"),
                    CoreEvent::Run { .. }
                    | CoreEvent::PrinterLink { .. }
                    | CoreEvent::VersionFiles { .. }
                    | CoreEvent::ReviewCycle { .. } => {}
                }
            }
            assert_eq!(core.print_status(&job_id).await.unwrap(), before);
        }

        // Once matched, a report naming another job neither updates the job nor moves the
        // match: it is the printer's status only. The job above has its end, so the file is
        // handed off again for this.
        let again = handed_off_job(&core, path, 2);
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Box-v3-0123abcd", "mc_percent": 7}}"#,
            r#"{"print": {"command": "push_status", "subtask_name": "someone-elses-print",
                "mc_percent": 60}}"#,
        ])))
        .unwrap();
        let switched: Vec<Option<String>> = until_ended(&mut events)
            .await
            .into_iter()
            .filter_map(|event| match event {
                CoreEvent::Printer { status } => Some(status.job_id),
                _ => None,
            })
            .collect();
        assert_eq!(switched, [Some(again.clone()), None, None]);
        let job = core.print_status(&again).await.unwrap();
        assert_eq!(job.status, "handed_off");
        assert_eq!(job.detail.progress_percent, Some(7));

        // The same file handed off once more: the newest hand-off without an end is
        // followed, still by its file.
        let twin = handed_off_job(&core, path, 3);
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "gcode_file": "/data/Box-v3-0123abcd.gcode.3mf", "mc_percent": 1}}"#,
        ])))
        .unwrap();
        let claimed: Vec<String> = printer_jobs(&until_ended(&mut events).await)
            .into_iter()
            .flatten()
            .collect();
        assert!(
            !claimed.is_empty() && claimed.iter().all(|id| *id == twin),
            "{claimed:?}"
        );
        assert_eq!(
            core.print_status(&twin)
                .await
                .unwrap()
                .detail
                .phase
                .as_deref(),
            Some("printing")
        );

        // The access code is in no event, no audit row, no setting and no setup.
        let shown = format!(
            "{} {} {} {}",
            serde_json::to_string(&seen).unwrap(),
            serde_json::to_string(&core.audit_log(None, 1000).await.unwrap()).unwrap(),
            serde_json::to_string(&core.settings_get().await.unwrap()).unwrap(),
            serde_json::to_string(&core.printer_lan_get().await.unwrap()).unwrap(),
        );
        assert!(!shown.contains(CODE));
        assert_eq!(core.printer_lan_key_status().await.unwrap(), "secret_store");
    }

    const HASH_A: &str = "00112233445566778899aabbccddeeff";
    const HASH_B: &str = "ffeeddccbbaa99887766554433221100";

    /// The `job_id` of every `Printer` event of a session.
    fn printer_jobs(seen: &[CoreEvent]) -> Vec<Option<String>> {
        seen.iter()
            .filter_map(|event| match event {
                CoreEvent::Printer { status } => Some(status.job_id.clone()),
                _ => None,
            })
            .collect()
    }

    /// The messages of the job's `Status` events in a session.
    fn status_messages(seen: &[CoreEvent], job_id: &str) -> Vec<String> {
        seen.iter()
            .filter_map(|event| match event {
                CoreEvent::Print {
                    job_id: id,
                    event: PrintEvent::Status { job },
                    ..
                } if id == job_id => job.detail.message.clone(),
                _ => None,
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_picture_now_waits_for_no_scheduled_still_and_is_refused_while_one_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let mut settings = core.settings_get().await.unwrap();
        settings.camera.enabled = true;
        core.settings_set(settings).await.unwrap();
        let turn = core.camera_turn_for_tests();
        let busy = core.camera_take_picture(false).await.unwrap_err();
        assert_eq!(busy.to_string(), crate::camera::CAMERA_BUSY);
        drop(turn);
        // Free again: refused for what is missing (no decoder here), not for the turn.
        let missing = core.camera_take_picture(false).await.unwrap_err();
        assert_ne!(missing.to_string(), crate::camera::CAMERA_BUSY);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_followed_job_asks_the_camera_after_its_first_layer_at_its_last_and_at_its_end() {
        use crate::camera_stills::Moment;
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        core.printer_lan_key_set(CODE.into()).await.unwrap();
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        let job_id = handed_off_job(&core, "/mnt/d/Models/Hotend/Box-v3-0123abcd.gcode.3mf", 1);
        let mut events = core.events();

        let mut stills = core.printer_watch_stills_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING", "stg_cur": 0,
                "subtask_name": "Someone-elses-print", "layer_num": 5, "total_layer_num": 9}}"#,
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING", "stg_cur": 0,
                "subtask_name": "Box-v3-0123abcd", "mc_percent": 1, "mc_remaining_time": 30,
                "layer_num": 1, "total_layer_num": 50}}"#,
            r#"{"print": {"command": "push_status", "layer_num": 2, "mc_percent": 4}}"#,
            r#"{"print": {"command": "push_status", "layer_num": 3, "mc_percent": 6}}"#,
            r#"{"print": {"command": "push_status", "layer_num": 50, "mc_percent": 99,
                "mc_remaining_time": 1}}"#,
            r#"{"print": {"command": "push_status", "gcode_state": "FINISH", "mc_percent": 100,
                "mc_remaining_time": 0}}"#,
            r#"{"print": {"command": "push_status", "bed_temper": 40}}"#,
        ])));
        until_ended(&mut events).await;

        let mut asked = Vec::new();
        while let Ok(request) = stills.try_recv() {
            asked.push(request);
        }
        assert_eq!(
            asked.iter().map(|r| r.moment).collect::<Vec<_>>(),
            [Moment::FirstLayer, Moment::LastLayer, Moment::End],
            "another print and the reports after the end ask for nothing"
        );
        assert!(asked.iter().all(|r| r.job_id == job_id));
        assert_eq!(
            asked
                .iter()
                .map(|r| (r.layer, r.total_layers))
                .collect::<Vec<_>>(),
            [
                (Some(2), Some(50)),
                (Some(50), Some(50)),
                (Some(50), Some(50))
            ]
        );

        // Nothing was taken here (the requests went to the test's queue): the print keeps no
        // stills, and removing none is fine. A job that does not exist is refused.
        let shown = core.print_camera_pictures(&job_id).await.unwrap();
        assert!(shown.stills.is_empty() && !shown.rested);
        let left = core.print_camera_pictures_delete(&job_id).await.unwrap();
        assert!(left.stills.is_empty());
        assert!(
            core.print_camera_pictures("00000000-0000-4000-8000-00000000dead")
                .await
                .is_err()
        );
        assert!(core.print_camera_pictures_delete("../x").await.is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_job_is_followed_by_its_label_when_the_layer_counts_do_not_disagree() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        core.printer_lan_key_set(CODE.into()).await.unwrap();
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        // The printer was seen once (2026-12-04) reporting a hand-off by its label alone,
        // without the hash of the placed file's name.
        let path = format!("/mnt/d/Models/Hotend/Tray-v2-0a1b2c3d-{HASH_A}.gcode.3mf");
        let job_id = handed_off_job_with_layers(&core, &path, 1, Some(40));
        let mut events = core.events();

        // Equal layer counts: matched by the name, and the words say how.
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Tray-v2-0a1b2c3d", "mc_percent": 10, "layer_num": 4,
                "total_layer_num": 40}}"#,
        ])))
        .unwrap();
        let seen = until_ended(&mut events).await;
        let running = seen
            .iter()
            .find_map(|event| match event {
                CoreEvent::Printer { status } if status.connected => Some(status.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(running.job_id.as_deref(), Some(job_id.as_str()));
        assert_eq!(running.matched_by, Some(MatchedBy::Name));
        let message = core
            .print_status(&job_id)
            .await
            .unwrap()
            .detail
            .message
            .unwrap();
        assert!(
            message.contains(
                "matched only by the job name `Tray-v2-0a1b2c3d` and its layer count (40)"
            ) && message.contains("the print may not be the checked file")
                && !message.contains("matched by the job name"),
            "{message}"
        );

        // Unequal layer counts: not this job, only the printer's status.
        let before = core.print_status(&job_id).await.unwrap();
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Tray-v2-0a1b2c3d", "mc_percent": 20,
                "total_layer_num": 41}}"#,
        ])))
        .unwrap();
        let seen = until_ended(&mut events).await;
        assert!(printer_jobs(&seen).iter().all(Option::is_none));
        assert!(status_messages(&seen, &job_id).is_empty());
        assert_eq!(core.print_status(&job_id).await.unwrap(), before);

        // The printer's count unknown: matched on the name alone, and the words say so; a
        // later report with an unequal count ends the match and says why.
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Tray-v2-0a1b2c3d", "mc_percent": 30}}"#,
            r#"{"print": {"command": "push_status", "total_layer_num": 41,
                "mc_percent": 31}}"#,
            r#"{"print": {"command": "push_status", "mc_percent": 32}}"#,
        ])))
        .unwrap();
        let seen = until_ended(&mut events).await;
        assert_eq!(
            printer_jobs(&seen),
            [Some(job_id.clone()), None, None, None],
            "matched, released by the unequal count, then the printer's status only"
        );
        let messages = status_messages(&seen, &job_id);
        assert!(
            messages.iter().any(|m| m.contains(
                "matched only by the job name `Tray-v2-0a1b2c3d` alone (the layer counts could \
                 not be compared)"
            )),
            "{messages:?}"
        );
        let job = core.print_status(&job_id).await.unwrap();
        assert_eq!(job.status, "handed_off");
        assert_eq!(
            job.detail.message.as_deref(),
            Some(
                "no longer followed: the printer's job `Tray-v2-0a1b2c3d` has 41 layers and \
                 the checked file has 40, so it is not this job"
            )
        );
        assert_eq!(messages.last(), job.detail.message.as_ref());
        assert_eq!(
            job.detail.progress_percent,
            Some(30),
            "nothing after the release"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_label_matches_one_recent_job_only_and_never_stands_for_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        core.printer_lan_key_set(CODE.into()).await.unwrap();
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        let mut events = core.events();

        // Older than 14 days: the label no longer matches; the full name still does.
        let old = handed_off_job_with_layers(
            &core,
            &format!("/h/Lamp-v1-11223344-{HASH_A}.gcode.3mf"),
            1,
            Some(10),
        );
        let fifteen_days = 15 * 24 * 60 * 60 * 1000;
        core.store_for_tests()
            .set_print_job_created_for_tests(&old, now_ms() - fifteen_days)
            .unwrap();
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Lamp-v1-11223344", "total_layer_num": 10}}"#,
        ])))
        .unwrap();
        assert!(
            printer_jobs(&until_ended(&mut events).await)
                .iter()
                .all(Option::is_none)
        );
        let full = format!(
            r#"{{"print": {{"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Lamp-v1-11223344-{HASH_A}", "total_layer_num": 10}}}}"#
        );
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[full.as_str()])))
            .unwrap();
        let seen = until_ended(&mut events).await;
        let matched: Vec<_> = seen
            .iter()
            .filter_map(|event| match event {
                CoreEvent::Printer { status } if status.connected => {
                    Some((status.job_id.clone(), status.matched_by))
                }
                _ => None,
            })
            .collect();
        assert_eq!(matched, [(Some(old.clone()), Some(MatchedBy::File))]);

        // Two recent jobs with the same label: neither is claimed.
        let first = handed_off_job_with_layers(
            &core,
            &format!("/h/Cup-v1-55667788-{HASH_A}.gcode.3mf"),
            2,
            Some(12),
        );
        let second = handed_off_job_with_layers(
            &core,
            &format!("/h/Cup-v1-55667788-{HASH_B}.gcode.3mf"),
            3,
            Some(12),
        );
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Cup-v1-55667788", "total_layer_num": 12}}"#,
        ])))
        .unwrap();
        let seen = until_ended(&mut events).await;
        assert!(printer_jobs(&seen).iter().all(Option::is_none));
        for job_id in [&first, &second] {
            assert_eq!(core.print_status(job_id).await.unwrap().detail.phase, None);
        }

        // The short form against the same two: equal counts, and unknown on the printer's
        // side, are not guessed at.
        for report in [
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Cup-v1", "total_layer_num": 12}}"#,
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Cup-v1"}}"#,
        ] {
            core.printer_watch_source_for_tests(Box::new(Scripted::new(&[report])))
                .unwrap();
            assert!(
                printer_jobs(&until_ended(&mut events).await)
                    .iter()
                    .all(Option::is_none)
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_end_keeps_the_printers_words_and_suggests_failed_and_a_cancel_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        core.printer_lan_key_set(CODE.into()).await.unwrap();
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        let failed = handed_off_job_with_layers(
            &core,
            &format!("/h/Gear-v1-0a1b2c3d-{HASH_A}.gcode.3mf"),
            1,
            Some(20),
        );
        let mut events = core.events();
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Gear-v1-0a1b2c3d", "total_layer_num": 20, "mc_percent": 50}}"#,
            r#"{"print": {"command": "push_status", "gcode_state": "FAILED",
                "hms": [{"attr": 50331904, "code": 65543}]}}"#,
        ])))
        .unwrap();
        let seen = until_ended(&mut events).await;
        let job = core.print_status(&failed).await.unwrap();
        assert_eq!(job.status, "handed_off");
        let end = job.detail.printer_end.clone().unwrap();
        assert_eq!(end.ended, PrinterEnded::Failed);
        assert_eq!(end.suggested, Some(SuggestedOutcome::Failed));
        assert_eq!(end.matched, MatchedBy::Name);
        let words = end.words.clone().unwrap();
        assert!(
            words.contains("HMS_0300_0100_0001_0007")
                && words.chars().count() <= 160
                && !words.contains('\n')
                && !words.contains('"'),
            "{words}"
        );
        assert!(
            status_messages(&seen, &failed)
                .iter()
                .any(|m| m.starts_with("the printer reports this job failed"))
        );

        // A cancel: kept, nothing suggested, no words.
        let cancelled = handed_off_job_with_layers(
            &core,
            &format!("/h/Gear-v2-11223344-{HASH_B}.gcode.3mf"),
            2,
            None,
        );
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[
            r#"{"print": {"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Gear-v2-11223344", "mc_percent": 5}}"#,
            r#"{"print": {"command": "push_status", "gcode_state": "FAILED",
                "print_error": 50348044}}"#,
        ])))
        .unwrap();
        until_ended(&mut events).await;
        let end = core
            .print_status(&cancelled)
            .await
            .unwrap()
            .detail
            .printer_end
            .unwrap();
        assert_eq!(
            (end.ended, end.words, end.suggested),
            (PrinterEnded::Cancelled, None, None)
        );
    }

    /// The jobs a session's connected `Printer` events were matched to, and how.
    fn matches(seen: &[CoreEvent]) -> Vec<(Option<String>, Option<MatchedBy>)> {
        seen.iter()
            .filter_map(|event| match event {
                CoreEvent::Printer { status } if status.connected => {
                    Some((status.job_id.clone(), status.matched_by))
                }
                _ => None,
            })
            .collect()
    }

    /// A report of the job `name` in `state` (`RUNNING`, `FINISH`), 20 layers.
    fn job_report(name: &str, state: &str, percent: u32) -> String {
        format!(
            r#"{{"print": {{"command": "push_status", "gcode_state": "{state}",
                "subtask_name": "{name}", "mc_percent": {percent}, "total_layer_num": 20}}}}"#
        )
    }

    /// Every event until the supervisor stopped.
    async fn until_stopped(
        events: &mut tokio::sync::broadcast::Receiver<CoreEvent>,
    ) -> Vec<CoreEvent> {
        let mut seen = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(20), events.recv())
                .await
                .expect("the supervisor stops")
                .unwrap();
            let last = matches!(&event, CoreEvent::PrinterLink { link } if link.state == "stopped");
            seen.push(event);
            if last {
                return seen;
            }
        }
    }

    /// One supervised run (one follower) over these sessions, then a certificate stop.
    async fn supervised(core: &Core, sessions: Vec<Vec<String>>) -> Vec<CoreEvent> {
        let mut events = core.events();
        let (lan, follower) = core.printer_watch_parts_for_tests();
        let script = sessions.into_iter().map(Attempt::Reports).collect();
        lan.start_supervised_with(
            Box::new(ScriptedConnector(script, LinkFailure::Certificate)),
            follower,
            1000,
        )
        .unwrap();
        until_stopped(&mut events).await
    }

    /// The `Status` events of a job.
    fn status_events(seen: &[CoreEvent], job_id: &str) -> usize {
        seen.iter()
            .filter(|event| {
                matches!(event, CoreEvent::Print { job_id: id, event: PrintEvent::Status { .. }, .. } if id == job_id)
            })
            .count()
    }

    /// Any job event of a job.
    fn job_events(seen: &[CoreEvent], job_id: &str) -> usize {
        seen.iter()
            .filter(|event| matches!(event, CoreEvent::Print { job_id: id, .. } if id == job_id))
            .count()
    }

    async fn linked_core(dir: &Path) -> Core {
        let core = core(dir).await;
        core.printer_lan_key_set(CODE.into()).await.unwrap();
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        core
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_follower_follows_another_file_after_the_first_job_ended() {
        let dir = tempfile::tempdir().unwrap();
        let core = linked_core(dir.path()).await;
        let a = format!("Arm-v1-0a1b2c3d-{HASH_A}");
        let b = format!("Base-v1-0a1b2c3d-{HASH_B}");
        let job_a = handed_off_job_with_layers(&core, &format!("/h/{a}.gcode.3mf"), 1, Some(20));
        let job_b = handed_off_job_with_layers(&core, &format!("/h/{b}.gcode.3mf"), 2, Some(20));
        supervised(
            &core,
            vec![
                vec![job_report(&a, "RUNNING", 10), job_report(&a, "FINISH", 100)],
                vec![job_report(&b, "RUNNING", 10), job_report(&b, "FINISH", 100)],
            ],
        )
        .await;
        assert!(
            core.print_status(&job_a)
                .await
                .unwrap()
                .detail
                .printer_end
                .is_some()
        );
        let followed = core.print_status(&job_b).await.unwrap();
        assert!(followed.detail.printer_end.is_some());
        assert!(followed.asks_report);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn another_name_ends_the_hold_and_a_job_without_an_end_says_so_and_asks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let core = linked_core(dir.path()).await;
        let a = format!("Arm-v1-0a1b2c3d-{HASH_A}");
        let b = format!("Base-v1-0a1b2c3d-{HASH_B}");
        let job_a = handed_off_job_with_layers(&core, &format!("/h/{a}.gcode.3mf"), 1, Some(20));
        let job_b = handed_off_job_with_layers(&core, &format!("/h/{b}.gcode.3mf"), 2, Some(20));
        supervised(
            &core,
            vec![vec![
                job_report(&a, "RUNNING", 10),
                job_report(&b, "RUNNING", 5),
                job_report(&b, "FINISH", 100),
            ]],
        )
        .await;
        let left = core.print_status(&job_a).await.unwrap();
        assert!(left.detail.printer_end.is_none());
        assert!(!left.asks_report);
        let message = left.detail.message.unwrap();
        assert!(
            message.contains(&format!("the printer now reports another job `{b}`")),
            "{message}"
        );
        assert!(
            core.print_status(&job_b)
                .await
                .unwrap()
                .detail
                .printer_end
                .is_some()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_same_file_handed_off_after_an_end_moves_the_hold_only_when_the_printer_runs_it() {
        let dir = tempfile::tempdir().unwrap();
        let core = linked_core(dir.path()).await;
        let x = format!("Clip-v2-0a1b2c3d-{HASH_A}");
        let path = format!("/h/{x}.gcode.3mf");
        let first = handed_off_job_with_layers(&core, &path, 1, Some(20));
        let mut events = core.events();
        let (lan, follower) = core.printer_watch_parts_for_tests();
        let (go, wait) = std::sync::mpsc::channel();
        let script = VecDeque::from([
            Attempt::Reports(vec![
                job_report(&x, "RUNNING", 10),
                job_report(&x, "FINISH", 100),
            ]),
            Attempt::Wait(wait),
            Attempt::Reports(vec![job_report(&x, "FINISH", 100)]),
            Attempt::Reports(vec![job_report(&x, "RUNNING", 3)]),
            Attempt::Reports(vec![job_report(&x, "FINISH", 100)]),
        ]);
        lan.start_supervised_with(
            Box::new(ScriptedConnector(script, LinkFailure::Certificate)),
            follower,
            1000,
        )
        .unwrap();
        // The first job's end, then the same file handed off again.
        loop {
            let event = tokio::time::timeout(Duration::from_secs(20), events.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(&event, CoreEvent::Print { job_id, event: PrintEvent::Status { job }, .. }
                if *job_id == first && job.detail.printer_end.is_some())
            {
                break;
            }
        }
        let end = core.print_status(&first).await.unwrap().detail.printer_end;
        let second = handed_off_job_with_layers(&core, &path, 2, Some(20));
        let before = core.print_status(&second).await.unwrap();
        go.send(()).unwrap();
        // The repeated FINISH session, then RUNNING and FINISH sessions.
        let seen = until_stopped(&mut events).await;
        let printed: Vec<Option<String>> = printer_jobs(&seen);
        let at = printed
            .iter()
            .position(|id| id.as_deref() == Some(second.as_str()))
            .expect("the second job is followed");
        assert!(
            printed[..at]
                .iter()
                .all(|id| id.as_deref() != Some(second.as_str())),
            "{printed:?}"
        );
        let after = core.print_status(&second).await.unwrap();
        assert_ne!(after, before);
        assert!(after.detail.printer_end.is_some());
        assert_eq!(
            core.print_status(&first).await.unwrap().detail.printer_end,
            end
        );
        // The repeated FINISH was shown with the first job, still held; the second job's
        // first report is the running one.
        assert_eq!(
            printed[at - 1].as_deref(),
            Some(first.as_str()),
            "{printed:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_end_seen_first_beside_an_ended_sibling_waits_for_the_name_to_run() {
        for by_label in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let core = linked_core(dir.path()).await;
            let label = "Peg-v1-0a1b2c3d";
            let path = format!("/h/{label}-{HASH_A}.gcode.3mf");
            // The form really observed: the label without the file's hash.
            let name = if by_label {
                label.to_owned()
            } else {
                format!("{label}-{HASH_A}")
            };
            let mut events = core.events();
            let fresh = |reports: Vec<String>| {
                let reports: Vec<&str> = reports.iter().map(String::as_str).collect();
                core.printer_watch_source_for_tests(Box::new(Scripted::new(&reports)))
                    .unwrap();
            };
            // A single hand-off whose first report is its end: the end is recorded.
            let first = handed_off_job_with_layers(&core, &path, 1, Some(20));
            fresh(vec![job_report(&name, "FINISH", 100)]);
            until_ended(&mut events).await;
            assert!(
                core.print_status(&first)
                    .await
                    .unwrap()
                    .detail
                    .printer_end
                    .is_some()
            );
            // The same file again; the first report is an end: no match, no question.
            let second = handed_off_job_with_layers(&core, &path, 2, Some(20));
            fresh(vec![job_report(&name, "FINISH", 100)]);
            let seen = until_ended(&mut events).await;
            assert_eq!(job_events(&seen, &second), 0);
            assert!(
                printer_jobs(&seen).iter().all(Option::is_none),
                "{by_label}"
            );
            let waiting = core.print_status(&second).await.unwrap();
            assert!(waiting.detail.printer_end.is_none() && !waiting.asks_report);
            // Running, then finished: it is followed and asks.
            fresh(vec![
                job_report(&name, "RUNNING", 5),
                job_report(&name, "FINISH", 100),
            ]);
            until_ended(&mut events).await;
            let done = core.print_status(&second).await.unwrap();
            assert!(done.detail.printer_end.is_some(), "{by_label}");
            assert!(done.asks_report, "{by_label}");
        }
    }

    /// A report of the job `name` in `state` without a layer count (`IDLE`, `PREPARE`).
    fn bare_report(name: &str, state: &str) -> String {
        format!(
            r#"{{"print": {{"command": "push_status", "gcode_state": "{state}",
                "subtask_name": "{name}"}}}}"#
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn idle_starts_no_hold_and_preparing_does() {
        let dir = tempfile::tempdir().unwrap();
        let core = linked_core(dir.path()).await;
        let x = format!("Clip-v2-0a1b2c3d-{HASH_A}");
        let path = format!("/h/{x}.gcode.3mf");
        let mut events = core.events();
        let fresh = |reports: Vec<String>| {
            let reports: Vec<&str> = reports.iter().map(String::as_str).collect();
            core.printer_watch_source_for_tests(Box::new(Scripted::new(&reports)))
                .unwrap();
        };
        let first = handed_off_job_with_layers(&core, &path, 1, Some(20));
        fresh(vec![job_report(&x, "FINISH", 100)]);
        until_ended(&mut events).await;
        assert!(
            core.print_status(&first)
                .await
                .unwrap()
                .detail
                .printer_end
                .is_some()
        );
        // A fresh follower beside the ended sibling: FINISH, then idle with the name.
        let second = handed_off_job_with_layers(&core, &path, 2, Some(20));
        let before = core.print_status(&second).await.unwrap();
        fresh(vec![job_report(&x, "FINISH", 100), bare_report(&x, "IDLE")]);
        let seen = until_ended(&mut events).await;
        assert_eq!(job_events(&seen, &second), 0);
        assert_eq!(core.print_status(&second).await.unwrap(), before);
        // Preparing matches it.
        fresh(vec![bare_report(&x, "PREPARE")]);
        let seen = until_ended(&mut events).await;
        assert!(
            printer_jobs(&seen).contains(&Some(second.clone())),
            "{:?}",
            printer_jobs(&seen)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn after_an_end_the_same_name_idle_keeps_the_ended_hold() {
        let dir = tempfile::tempdir().unwrap();
        let core = linked_core(dir.path()).await;
        let x = format!("Clip-v2-0a1b2c3d-{HASH_A}");
        let path = format!("/h/{x}.gcode.3mf");
        let first = handed_off_job_with_layers(&core, &path, 1, Some(20));
        let mut events = core.events();
        let (lan, follower) = core.printer_watch_parts_for_tests();
        let (go, wait) = std::sync::mpsc::channel();
        let script = VecDeque::from([
            Attempt::Reports(vec![
                job_report(&x, "RUNNING", 10),
                job_report(&x, "FINISH", 100),
            ]),
            Attempt::Wait(wait),
            Attempt::Reports(vec![bare_report(&x, "IDLE")]),
        ]);
        lan.start_supervised_with(
            Box::new(ScriptedConnector(script, LinkFailure::Certificate)),
            follower,
            1000,
        )
        .unwrap();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(20), events.recv())
                .await
                .unwrap()
                .unwrap();
            if matches!(&event, CoreEvent::Print { job_id, event: PrintEvent::Status { job }, .. }
                if *job_id == first && job.detail.printer_end.is_some())
            {
                break;
            }
        }
        // An open sibling of the same file, then the printer idle with that name.
        let second = handed_off_job_with_layers(&core, &path, 2, Some(20));
        let before = core.print_status(&second).await.unwrap();
        go.send(()).unwrap();
        let seen = until_stopped(&mut events).await;
        assert_eq!(job_events(&seen, &second), 0);
        assert_eq!(core.print_status(&second).await.unwrap(), before);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reconnect_in_the_middle_of_a_print_keeps_the_hold() {
        let dir = tempfile::tempdir().unwrap();
        let core = linked_core(dir.path()).await;
        let a = format!("Arm-v1-0a1b2c3d-{HASH_A}");
        let job_a = handed_off_job_with_layers(&core, &format!("/h/{a}.gcode.3mf"), 1, Some(20));
        let seen = supervised(
            &core,
            vec![
                vec![job_report(&a, "RUNNING", 10)],
                vec![job_report(&a, "RUNNING", 50)],
                vec![job_report(&a, "FINISH", 100)],
            ],
        )
        .await;
        // One Status when it was matched, one when its end was recorded.
        assert_eq!(status_events(&seen, &job_a), 2);
        let job = core.print_status(&job_a).await.unwrap();
        assert!(job.detail.printer_end.is_some());
        assert!(seen.iter().any(|e| matches!(
            e,
            CoreEvent::Print { job_id, event: PrintEvent::Progress { percent: 50, .. }, .. } if *job_id == job_a
        )));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_name_whose_only_job_has_its_end_is_shown_with_it_and_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let core = linked_core(dir.path()).await;
        let a = format!("Arm-v1-0a1b2c3d-{HASH_A}");
        let job_a = handed_off_job_with_layers(&core, &format!("/h/{a}.gcode.3mf"), 1, Some(20));
        let mut events = core.events();
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[job_report(
            &a, "FINISH", 100,
        )
        .as_str()])))
            .unwrap();
        until_ended(&mut events).await;
        let before = core.print_status(&job_a).await.unwrap();
        assert!(before.detail.printer_end.is_some());
        // The next day: a fresh follower, the printer still shows the finished job.
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[job_report(
            &a, "FINISH", 100,
        )
        .as_str()])))
            .unwrap();
        let seen = until_ended(&mut events).await;
        assert!(matches(&seen).contains(&(Some(job_a.clone()), Some(MatchedBy::File))));
        assert_eq!(job_events(&seen, &job_a), 0);
        assert_eq!(core.print_status(&job_a).await.unwrap(), before);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_same_file_handed_off_again_is_followed_on_its_newest_hand_off_without_an_end() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        core.printer_lan_key_set(CODE.into()).await.unwrap();
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        let mut events = core.events();
        let path = format!("/h/Clip-v2-0a1b2c3d-{HASH_A}.gcode.3mf");
        let report = |state: &str| {
            format!(
                r#"{{"print": {{"command": "push_status", "gcode_state": "{state}",
                    "subtask_name": "Clip-v2-0a1b2c3d-{HASH_A}", "total_layer_num": 20}}}}"#
            )
        };
        let session = |reports: Vec<String>| {
            let reports: Vec<&str> = reports.iter().map(String::as_str).collect();
            core.printer_watch_source_for_tests(Box::new(Scripted::new(&reports)))
                .unwrap();
        };

        // Two hand-offs of one file: the newer one is followed, by its file, and asks.
        let first = handed_off_job_with_layers(&core, &path, 1, Some(20));
        core.store_for_tests()
            .set_print_job_created_for_tests(&first, now_ms() - 60_000)
            .unwrap();
        let second = handed_off_job_with_layers(&core, &path, 2, Some(20));
        session(vec![report("RUNNING"), report("FINISH")]);
        let seen = until_ended(&mut events).await;
        assert!(
            matches(&seen)
                .iter()
                .all(|m| *m == (Some(second.clone()), Some(MatchedBy::File))),
            "{:?}",
            matches(&seen)
        );
        let followed = core.print_status(&second).await.unwrap();
        assert!(followed.detail.printer_end.is_some());
        assert!(followed.asks_report);
        assert!(
            core.print_status(&first)
                .await
                .unwrap()
                .detail
                .printer_end
                .is_none()
        );

        // After its end, a third hand-off of the same file: the third is followed.
        let third = handed_off_job_with_layers(&core, &path, 3, Some(20));
        session(vec![report("RUNNING")]);
        assert_eq!(
            matches(&until_ended(&mut events).await),
            [(Some(third.clone()), Some(MatchedBy::File))]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_name_form_does_not_count_a_job_the_printer_already_reported_the_end_of() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        core.printer_lan_key_set(CODE.into()).await.unwrap();
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        let mut events = core.events();
        let short = |state: &str| {
            format!(
                r#"{{"print": {{"command": "push_status", "gcode_state": "{state}",
                    "subtask_name": "Peg-v1", "total_layer_num": 12}}}}"#
            )
        };
        let one = handed_off_job_with_layers(
            &core,
            &format!("/h/Peg-v1-0a1b2c3d-{HASH_A}.gcode.3mf"),
            1,
            Some(12),
        );
        let finish = short("FINISH");
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[finish.as_str()])))
            .unwrap();
        until_ended(&mut events).await;
        assert!(
            core.print_status(&one)
                .await
                .unwrap()
                .detail
                .printer_end
                .is_some()
        );

        // A second slice with the same layer count: the ended one does not count, so the
        // short form has exactly one candidate.
        let two = handed_off_job_with_layers(
            &core,
            &format!("/h/Peg-v1-99887766-{HASH_B}.gcode.3mf"),
            2,
            Some(12),
        );
        let running = short("RUNNING");
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[running.as_str()])))
            .unwrap();
        assert_eq!(
            matches(&until_ended(&mut events).await),
            [(Some(two), Some(MatchedBy::ShortName))]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_label_without_its_eight_hex_matches_the_one_job_whose_layers_agree() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        core.printer_lan_key_set(CODE.into()).await.unwrap();
        core.printer_lan_set("192.168.1.50", SERIAL).await.unwrap();
        let mut events = core.events();
        let short = |layers: &str| {
            format!(
                r#"{{"print": {{"command": "push_status", "gcode_state": "RUNNING",
                    "subtask_name": "Hook-v4"{layers}}}}}"#
            )
        };

        // One new-label job: the short form matches it, and says it is a name match.
        let one = handed_off_job_with_layers(
            &core,
            &format!("/h/Hook-v4-0a1b2c3d-{HASH_A}.gcode.3mf"),
            1,
            Some(30),
        );
        let report = short("");
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[report.as_str()])))
            .unwrap();
        let seen = until_ended(&mut events).await;
        assert_eq!(
            matches(&seen),
            [(Some(one.clone()), Some(MatchedBy::ShortName))]
        );
        let message = core
            .print_status(&one)
            .await
            .unwrap()
            .detail
            .message
            .unwrap();
        assert!(
            message.contains("matched only by the job name `Hook-v4` alone")
                && message.contains("the print may not be the checked file"),
            "{message}"
        );

        // A second slice of the same version with another layer count: the one whose count
        // agrees matches.
        let other = handed_off_job_with_layers(
            &core,
            &format!("/h/Hook-v4-99887766-{HASH_B}.gcode.3mf"),
            2,
            Some(31),
        );
        for (layers, job) in [(30, &one), (31, &other)] {
            let report = short(&format!(r#", "total_layer_num": {layers}"#));
            core.printer_watch_source_for_tests(Box::new(Scripted::new(&[report.as_str()])))
                .unwrap();
            let seen = until_ended(&mut events).await;
            assert_eq!(
                matches(&seen),
                [(Some(job.clone()), Some(MatchedBy::ShortName))]
            );
        }
        // Unknown on the printer's side: two candidates, no guess.
        let report = short("");
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[report.as_str()])))
            .unwrap();
        assert_eq!(matches(&until_ended(&mut events).await), [(None, None)]);

        // The full label and the full file name keep their precedence.
        let full = handed_off_job_with_layers(
            &core,
            &format!("/h/Hook-v4-{HASH_A}.gcode.3mf"),
            3,
            Some(31),
        );
        let report = short(r#", "total_layer_num": 31"#);
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[report.as_str()])))
            .unwrap();
        assert_eq!(
            matches(&until_ended(&mut events).await),
            [(Some(full.clone()), Some(MatchedBy::Name))],
            "an old-style job labelled `Hook-v4` is a full-label match"
        );
        let file = format!(
            r#"{{"print": {{"command": "push_status", "gcode_state": "RUNNING",
                "subtask_name": "Hook-v4-99887766-{HASH_B}", "total_layer_num": 99}}}}"#
        );
        core.printer_watch_source_for_tests(Box::new(Scripted::new(&[file.as_str()])))
            .unwrap();
        assert_eq!(
            matches(&until_ended(&mut events).await),
            [(Some(other.clone()), Some(MatchedBy::File))],
            "the placed file's name needs no layer count"
        );
    }
}
