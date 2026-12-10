//! A receive-only look at the camera of the linked printer, for one development test that a
//! person runs by hand ([`look`]; only `hotend-core`'s `camera-test` feature calls it, and
//! the application never enables that).
//!
//! Its connection, certificate checks, sign-in and RTSP steps before the stream are also
//! those of the still client ([`super::still`]), which the application uses to take one
//! picture: it writes exactly what [`look`] writes on the RTSP port. The watch view's held
//! stream ([`super::held`]) starts with them too, and may add OPTIONS to keep its session.
//!
//! What it finds out, per candidate port: whether a connection opens, which TLS version is
//! spoken, whether the access code is accepted, what kind of stream comes back (its stated
//! codec and picture size when known), and how many bytes arrive in a few seconds.
//!
//! Guarantees:
//! - **One address, checked like the status link.** A [`CameraTarget`] is a private-range
//!   or loopback IPv4 address (the tests' stand-in servers), as for the status listener;
//!   names are never looked up and nothing is discovered.
//! - **Never unchecked TLS.** The certificate is checked exactly as the status link checks
//!   it ([`Trust`]): it names the linked serial and either chains to the person's
//!   authorities or is the very certificate the person confirmed. A port that shows
//!   another certificate is left before anything is written, and the report says only
//!   [`Refusal::OtherCertificate`].
//! - **Receive only.** One TCP connection per port, never re-opened. What is written on it:
//!   - RTSP ([`Form::Rtsp`]): DESCRIBE; once more with the sign-in when the camera asks for
//!     it, and at most [`MAX_SIGN_INS`] times in all: again with the camera's new nonce when
//!     it refuses a Digest sign-in with another nonce (stale or not), or once with Basic when
//!     Digest was refused with the same nonce and the camera offered Basic too; then SETUP of the described video track, carried on the
//!     same connection, and PLAY: the requests RTSP needs before a stream sends anything. No
//!     other request (the connection is closed, without TEARDOWN). The watch view's held
//!     stream ([`super::held`]) starts the same way and may add OPTIONS; this test never does.
//!
//!   Once SETUP is sent, interleaved frames (RFC 2326 10.12: `$`, a channel byte, a two-byte
//!   length, the data) that come before an answer are read past and counted as received;
//!   so are a few empty lines before an answer's status line.
//!   - framed pictures ([`Form::Frames`]): the one 80-byte sign-in packet.
//!
//!   Nothing goes to the status link, no setting is changed and no command is sent.
//! - **Bounded.** Connecting waits at most [`Limits::connect_for`] (at most 5 s); the TLS
//!   handshake and the requests before the stream at most [`SETUP_FOR`]; reading at most
//!   [`Limits::read_for`] (at most [`MAX_READ_FOR`]); and at most [`Limits::max_bytes`]
//!   (at most [`MAX_BYTES`]) are read. Answers before the stream are capped too.
//! - **Nothing identifying in the report.** A [`PortReport`] holds no address, serial,
//!   access code or fingerprint. Of what the camera writes, it keeps numbers (status codes,
//!   sizes) and the codec name, cleaned and cut; the sign-in scheme is one of two fixed
//!   words. Of the camera's challenges it keeps the scheme, Digest's algorithm name (cleaned
//!   and cut), whether qop and stale were offered, and the realm's length and whether it is
//!   plain printable text: never the realm (it may carry an identifier), the nonce or the
//!   opaque value.
//! - The access code is written once per sign-in, from buffers that are wiped right after.
//!
//! Protocol facts. The source does not mention the X2D. The RTSP form was observed once on one
//! X2D: it signed Hotend in and sent H.264 pictures. The framed form is a guess for it: there
//! that port answered with an error and no picture. OpenBambuAPI
//! `video.md` for the RTSP form (port 322, path `/streaming/live/1`, user `bblp`, the
//! access code as password, TLS; off by default on H2 printers, where the connection then
//! closes at once) and the framed form (port 6000, TLS, an 80-byte sign-in packet of four
//! little-endian 32-bit words 0x40, 0x3000, 0, 0 and two 32-byte NUL-padded fields, user
//! and access code; then pictures, each after a 16-byte header whose first little-endian
//! word is the picture's size; JPEG); OpenBambuAPI `tls.md` for the certificate. RTSP:
//! RFC 2326; Digest sign-in: RFC 2617; SDP: RFC 4566; JPEG markers: ITU-T T.81.
//!
//! The framed form's first reply is read before anything is said about the access code. A
//! first reply of 8 bytes whose first word is minus one is the camera answering with an error
//! (observed; the source does not describe it, so its words are printed as numbers and not
//! read further): [`Refusal::CameraError`].

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustls::pki_types::ServerName;
use rustls::{ClientConnection, ProtocolVersion, StreamOwned};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::LanError;
use super::listen::{Trust, listen_address_allowed};
use super::tls::{self, Expect};
use crate::ident::Serial;
use crate::md5::Md5;
use crate::secret::AccessCode;

/// The user both camera forms sign in as.
pub const CAMERA_USER: &str = "bblp";
/// The RTSP port.
pub const RTSP_PORT: u16 = 322;
/// The RTSP stream's path.
pub const RTSP_PATH: &str = "/streaming/live/1";
/// The port of the framed picture stream.
pub const FRAMES_PORT: u16 = 6000;
/// The longest a port is read.
pub const MAX_READ_FOR: Duration = Duration::from_secs(5);
/// The most bytes read from a port.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
/// The longest the TLS handshake and the requests before the stream may take.
pub const SETUP_FOR: Duration = Duration::from_secs(5);
/// The longest connecting may take.
const MAX_CONNECT_FOR: Duration = Duration::from_secs(5);
/// The most sign-ins sent on the RTSP port in one look.
pub const MAX_SIGN_INS: usize = 3;
/// Caps on an RTSP answer before the stream.
const MAX_HEAD_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
/// The most bytes of empty lines read past before an answer's status line.
const MAX_BLANK_BYTES: usize = 8;
/// The largest picture a frame header may announce.
const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
/// How much of the first picture is kept to find its kind and size.
const FIRST_PICTURE_BYTES: usize = 64 * 1024;
const USER_AGENT: &str = "hotend-camera-test";

/// Which stream a port is expected to carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// RTSP over TLS.
    Rtsp,
    /// Pictures, each after a 16-byte header, over TLS.
    Frames,
}

impl Form {
    fn name(self) -> &'static str {
        match self {
            Self::Rtsp => "RTSP over TLS",
            Self::Frames => "framed pictures over TLS",
        }
    }
}

/// One port of the linked printer.
#[derive(Debug, Clone)]
pub struct CameraTarget {
    ip: Ipv4Addr,
    port: u16,
    serial: Serial,
    form: Form,
}

impl CameraTarget {
    /// The printer at `ip` (private range or loopback) with this serial, on `port`.
    pub fn new(ip: Ipv4Addr, port: u16, serial: Serial, form: Form) -> Result<Self, LanError> {
        if !listen_address_allowed(ip) {
            return Err(LanError::NotPrivate(ip));
        }
        Ok(Self {
            ip,
            port,
            serial,
            form,
        })
    }

    /// The port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The form expected on it.
    pub fn form(&self) -> Form {
        self.form
    }
}

/// How long and how much. Values above the module's caps are lowered to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Connecting (at most 5 s).
    pub connect_for: Duration,
    /// Reading the stream (at most [`MAX_READ_FOR`]).
    pub read_for: Duration,
    /// Bytes read from the stream (at most [`MAX_BYTES`]).
    pub max_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connect_for: Duration::from_secs(3),
            read_for: MAX_READ_FOR,
            max_bytes: MAX_BYTES,
        }
    }
}

impl Limits {
    pub(super) fn held(self) -> Self {
        Self {
            connect_for: self
                .connect_for
                .clamp(Duration::from_millis(1), MAX_CONNECT_FOR),
            read_for: self.read_for.min(MAX_READ_FOR),
            max_bytes: self.max_bytes.min(MAX_BYTES),
        }
    }
}

/// Why a port gave no stream, or stopped. Each says a plain class, never a name or address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Nothing listens on the port.
    Refused,
    /// Connecting or an answer took longer than allowed.
    TimedOut,
    /// Connecting failed for another reason (the system's word for it).
    Unreachable(String),
    /// The port accepted the connection and closed it before the secure connection.
    ClosedAtOnce,
    /// The port showed another certificate than the linked printer's.
    OtherCertificate,
    /// The secure connection failed (a plain class).
    Tls(String),
    /// The camera refused the access code.
    NotAuthorised,
    /// The connection closed after the sign-in, with no data.
    ClosedAfterSignIn,
    /// Connected, but no data arrived in the reading time.
    NoData,
    /// The framed form's first reply was an error: 8 bytes whose first word is minus one.
    CameraError {
        /// The reply's 16-byte header, as four little-endian 32-bit words.
        header: [u32; 4],
        /// The reply's two words, little-endian and signed.
        code: [i32; 2],
    },
    /// The camera answered a request with another status than 200.
    Answered {
        /// The request.
        request: &'static str,
        /// The RTSP status code.
        code: u16,
    },
    /// The camera did something this test does not follow (a fixed sentence).
    Protocol(&'static str),
    /// What came where the answer to `request` was waited for was not RTSP: its class
    /// (`stream data`, `blank lines`, `other text` or `other bytes`) and how many bytes had
    /// arrived, never the bytes.
    NotRtsp {
        request: &'static str,
        what: &'static str,
        bytes: usize,
    },
    /// The stream gave no whole key picture in the reading time (the still client).
    NoKeyPicture,
    /// More than the still client's byte cap arrived before a whole key picture.
    StillTooLarge,
    /// The camera did something this test does not follow while the answer to `request` was
    /// waited for (a fixed sentence).
    InAnswer {
        request: &'static str,
        sentence: &'static str,
    },
}

impl Refusal {
    /// One plain line.
    pub fn line(&self) -> String {
        match self {
            Self::Refused => "refused: nothing listens on this port".to_owned(),
            Self::TimedOut => "timed out".to_owned(),
            Self::Unreachable(kind) => format!("could not connect ({kind})"),
            Self::ClosedAtOnce => "closed at once, before the secure connection (on H2 printers \
                                   this is how the camera's LAN setting looks when it is off)"
                .to_owned(),
            Self::OtherCertificate => "another certificate than the linked one".to_owned(),
            Self::Tls(class) => format!("the secure connection failed: {class}"),
            Self::NotAuthorised => "not authorised: the access code was not accepted".to_owned(),
            Self::ClosedAfterSignIn => "closed after the sign-in with no data: the access code \
                                        was not accepted or the stream is off (this test \
                                        cannot tell which)"
                .to_owned(),
            Self::NoData => "connected, but no data arrived in the reading time".to_owned(),
            Self::CameraError { header, code } => format!(
                "the camera answered with an error: code words {} and {} (header words {}, {}, \
                 {}, {})",
                code[0], code[1], header[0], header[1], header[2], header[3]
            ),
            Self::Answered { request, code } => {
                format!("the camera answered {request} with RTSP status {code}")
            }
            Self::Protocol(sentence) => (*sentence).to_owned(),
            Self::NotRtsp {
                request,
                what,
                bytes,
            } => format!(
                "the answer to {request} is not RTSP: {what} came instead ({bytes} bytes had \
                 arrived)"
            ),
            Self::NoKeyPicture => {
                "no whole key picture arrived from the camera in the reading time".to_owned()
            }
            Self::StillTooLarge => {
                "more data than allowed arrived before a whole key picture".to_owned()
            }
            Self::InAnswer { request, sentence } => {
                format!("{sentence}, while waiting for the answer to {request}")
            }
        }
    }
}

/// The transport the camera chose in its SETUP answer, as fixed facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transport {
    /// Whether the stream is interleaved on the RTSP connection.
    pub interleaved: bool,
    /// Its two channel numbers, when stated.
    pub channels: Option<(u8, u8)>,
}

fn transport(value: &str) -> Transport {
    let interleaved = value
        .split(';')
        .find_map(|part| part.trim().strip_prefix("interleaved="));
    Transport {
        interleaved: interleaved.is_some(),
        channels: interleaved.and_then(|pair| {
            let (a, b) = pair.split_once('-')?;
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        }),
    }
}

/// Counts interleaved frames (`$`, channel, two-byte length, data) in what it is fed, until
/// the data is not in such frames.
#[derive(Debug, Default)]
struct Frames {
    counts: BTreeMap<u8, u64>,
    head: Vec<u8>,
    skip: usize,
    lost: bool,
}

impl Frames {
    fn feed(&mut self, mut data: &[u8]) {
        while !data.is_empty() && !self.lost {
            if self.skip > 0 {
                let n = self.skip.min(data.len());
                self.skip -= n;
                data = &data[n..];
                continue;
            }
            self.head.push(data[0]);
            data = &data[1..];
            if self.head[0] != b'$' {
                self.lost = true;
            } else if self.head.len() == 4 {
                *self.counts.entry(self.head[1]).or_default() += 1;
                self.skip = usize::from(u16::from_be_bytes([self.head[2], self.head[3]]));
                self.head.clear();
            }
        }
    }
}

/// What one port showed. Holds nothing that identifies the printer or the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortReport {
    pub port: u16,
    pub form: Form,
    /// Whether the TCP connection opened.
    pub connected: bool,
    /// The TLS version spoken, once the certificate was accepted (`1.2` or `1.3`).
    pub tls: Option<&'static str>,
    /// How the camera asked for the sign-in: `Basic`, `Digest`, `packet` (the framed
    /// form's sign-in packet) or `none asked`. After more than one try, the last one's.
    pub sign_in: Option<&'static str>,
    /// What the camera's first answer offered for the sign-in, in its order.
    pub offered: Vec<Offer>,
    /// Each sign-in sent, in order.
    pub tries: Vec<SignInTry>,
    /// Whether the access code was accepted, when that can be told.
    pub accepted: Option<bool>,
    /// The kind of stream.
    pub stream: Option<&'static str>,
    /// The stated codec, cleaned and cut.
    pub codec: Option<String>,
    /// The stated picture size, width by height.
    pub size: Option<(u32, u32)>,
    /// Bytes of the stream received.
    pub bytes: u64,
    /// Whether reading stopped at the byte cap.
    pub capped: bool,
    /// How long the stream was read.
    pub read_ms: u64,
    /// Why there was no stream, or why it stopped early.
    pub refusal: Option<Refusal>,
    /// The transport the camera chose in its SETUP answer.
    pub transport: Option<Transport>,
    /// Interleaved frames read, per channel (the first four channels).
    pub frames: Vec<(u8, u64)>,
    /// Whether data came that was not in interleaved frames after frames had come.
    pub unframed: bool,
}

impl PortReport {
    pub(super) fn new(port: u16, form: Form) -> Self {
        Self {
            port,
            form,
            connected: false,
            tls: None,
            sign_in: None,
            offered: Vec::new(),
            tries: Vec::new(),
            accepted: None,
            stream: None,
            codec: None,
            size: None,
            bytes: 0,
            capped: false,
            read_ms: 0,
            refusal: None,
            transport: None,
            frames: Vec::new(),
            unframed: false,
        }
    }

    /// Plain lines a person can paste.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!("port {} ({})", self.port, self.form.name())];
        lines.push(format!(
            "  connection: {}",
            if self.connected {
                "opened"
            } else {
                "not opened"
            }
        ));
        if let Some(version) = self.tls {
            lines.push(format!(
                "  TLS {version}, with the linked printer's certificate"
            ));
        }
        if !self.offered.is_empty() {
            let offered: Vec<String> = self.offered.iter().map(Offer::line).collect();
            lines.push(format!("  camera offered: {}", offered.join(", ")));
        }
        for (index, sent) in self.tries.iter().enumerate() {
            let mut verdict = if sent.accepted {
                "accepted".to_owned()
            } else if sent.stale {
                "not accepted, the camera said stale".to_owned()
            } else {
                "not accepted".to_owned()
            };
            match sent.new_nonce {
                Some(true) => verdict.push_str(", the camera sent a new nonce"),
                Some(false) => verdict.push_str(", the same nonce"),
                None => {}
            }
            lines.push(format!(
                "  sign-in try {}: {}, {verdict}",
                index + 1,
                sent.scheme
            ));
        }
        if let Some(scheme) = self.sign_in {
            let verdict = match self.accepted {
                Some(true) => "accepted",
                Some(false) => "not accepted",
                None if scheme == "none asked" => "not asked for",
                None => "cannot be told",
            };
            lines.push(format!("  access code: {verdict} (sign-in: {scheme})"));
        }
        if let Some(stream) = self.stream {
            let codec = self
                .codec
                .as_deref()
                .map_or_else(|| "codec not stated".to_owned(), |c| format!("codec {c}"));
            let size = self.size.map_or_else(
                || "size not stated".to_owned(),
                |(w, h)| format!("size {w}x{h}"),
            );
            lines.push(format!("  stream: {stream}; {codec}; {size}"));
        }
        if let Some(transport) = self.transport {
            lines.push(match (transport.interleaved, transport.channels) {
                (true, Some((a, b))) => {
                    format!("  transport: interleaved on the connection, channels {a} and {b}")
                }
                (true, None) => {
                    "  transport: interleaved on the connection, channels not stated".to_owned()
                }
                (false, _) => "  transport: not interleaved on the connection".to_owned(),
            });
        }
        if !self.frames.is_empty() {
            let counts: Vec<String> = self
                .frames
                .iter()
                .map(|(channel, count)| format!("channel {channel}: {count}"))
                .collect();
            lines.push(format!("  interleaved frames: {}", counts.join("; ")));
            if self.unframed {
                lines.push("  then data that was not in interleaved frames".to_owned());
            }
        }
        if self.stream.is_some() || self.bytes > 0 {
            lines.push(format!(
                "  received: {} bytes in {:.1} s{}",
                self.bytes,
                self.read_ms as f64 / 1000.0,
                if self.capped {
                    " (stopped at the byte cap)"
                } else {
                    ""
                }
            ));
        }
        if let Some(refusal) = &self.refusal {
            lines.push(format!("  stopped: {}", refusal.line()));
            if matches!(refusal, Refusal::CameraError { .. }) {
                lines.push(
                    "  hint: live view on the local network may be switched off on the printer"
                        .to_owned(),
                );
            }
        }
        lines
    }
}

/// Looks at one port: connects, checks the certificate, signs in, asks the stream to
/// describe itself where the form can, and reads for at most `limits.read_for`. The bytes
/// of the stream go to `keep` when it is given (a write error stops keeping, not reading).
pub fn look(
    target: &CameraTarget,
    trust: &Trust,
    code: &AccessCode,
    limits: Limits,
    keep: Option<&mut dyn Write>,
) -> PortReport {
    let limits = limits.held();
    let mut report = PortReport::new(target.port, target.form);
    let mut counter = Counter {
        bytes: 0,
        cap: limits.max_bytes as u64,
        capped: false,
        keep,
        frames: Frames::default(),
    };
    let outcome = run(target, trust, code, limits, &mut counter, &mut report);
    report.bytes = counter.bytes;
    report.capped = counter.capped;
    if target.form == Form::Rtsp {
        report.frames = counter
            .frames
            .counts
            .iter()
            .take(4)
            .map(|(channel, count)| (*channel, *count))
            .collect();
        report.unframed = !report.frames.is_empty() && counter.frames.lost;
    }
    if let Err(refusal) = outcome {
        report.refusal = Some(refusal);
    }
    report
}

fn run(
    target: &CameraTarget,
    trust: &Trust,
    code: &AccessCode,
    limits: Limits,
    counter: &mut Counter<'_>,
    report: &mut PortReport,
) -> Result<(), Refusal> {
    let mut link = open(target, trust, limits, report)?;
    let outcome = match target.form {
        Form::Rtsp => rtsp(&mut link, target, code, limits, counter, report),
        Form::Frames => frames(&mut link, code, limits, counter, report),
    };
    link.close();
    outcome
}

/// Counts the stream's bytes up to the cap and hands them to `keep`.
pub(super) struct Counter<'a> {
    pub(super) bytes: u64,
    cap: u64,
    capped: bool,
    keep: Option<&'a mut dyn Write>,
    /// The interleaved frames among what was taken.
    frames: Frames,
}

impl<'a> Counter<'a> {
    /// A counter of at most `cap` bytes, handing them to `keep` when given.
    pub(super) fn new(cap: u64, keep: Option<&'a mut dyn Write>) -> Self {
        Self {
            bytes: 0,
            cap,
            capped: false,
            keep,
            frames: Frames::default(),
        }
    }

    /// Takes what fits under the cap; returns that part.
    pub(super) fn take<'d>(&mut self, data: &'d [u8]) -> &'d [u8] {
        let room = self.cap.saturating_sub(self.bytes);
        let taken = &data[..data.len().min(usize::try_from(room).unwrap_or(usize::MAX))];
        if let Some(keep) = self.keep.as_mut()
            && keep.write_all(taken).is_err()
        {
            self.keep = None;
        }
        self.frames.feed(taken);
        self.bytes += taken.len() as u64;
        if self.bytes >= self.cap {
            self.capped = true;
        }
        taken
    }

    pub(super) fn full(&self) -> bool {
        self.bytes >= self.cap
    }
}

/// The TLS connection to one port, and what was read past the last answer.
pub(super) struct Link {
    stream: StreamOwned<ClientConnection, TcpStream>,
    pub(super) pending: Vec<u8>,
    /// When the steps before the stream must be done.
    setup_until: Instant,
}

fn expect(trust: &Trust, serial: &Serial) -> Result<Expect, Refusal> {
    match trust {
        Trust::Authorities(issuers) => Ok(Expect::Serial(serial.clone(), issuers.clone())),
        Trust::Pinned(sha256) => {
            let sha256 = sha256.trim().to_ascii_lowercase();
            if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Refusal::Protocol(
                    "the linked certificate's fingerprint is not a SHA-256 in hex",
                ));
            }
            Ok(Expect::Pinned(serial.clone(), sha256))
        }
    }
}

fn connect_refusal(error: &std::io::Error) -> Refusal {
    match error.kind() {
        ErrorKind::ConnectionRefused => Refusal::Refused,
        ErrorKind::TimedOut | ErrorKind::WouldBlock => Refusal::TimedOut,
        kind => Refusal::Unreachable(kind.to_string()),
    }
}

/// A plain class for a failed secure connection: never the error's own text, which may
/// carry what the certificate says.
pub(super) fn tls_class(error: &std::io::Error) -> String {
    match error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    {
        Some(rustls::Error::AlertReceived(alert)) => {
            format!("the camera ended it ({alert:?})")
        }
        Some(rustls::Error::PeerIncompatible(_)) => "no TLS version or cipher in common".to_owned(),
        Some(rustls::Error::InvalidMessage(_)) => "the port does not seem to speak TLS".to_owned(),
        _ => "unexpected handshake".to_owned(),
    }
}

fn closed(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
    )
}

pub(super) fn open(
    target: &CameraTarget,
    trust: &Trust,
    limits: Limits,
    report: &mut PortReport,
) -> Result<Link, Refusal> {
    let expect = expect(trust, &target.serial)?;
    let (config, seen) = tls::camera_client_config(expect)
        .map_err(|_| Refusal::Protocol("the secure connection could not be set up"))?;
    let address = SocketAddr::from((target.ip, target.port));
    let mut socket = TcpStream::connect_timeout(&address, limits.connect_for)
        .map_err(|e| connect_refusal(&e))?;
    report.connected = true;
    let setup_until = Instant::now() + SETUP_FOR;
    socket
        .set_read_timeout(Some(SETUP_FOR))
        .and_then(|()| socket.set_write_timeout(Some(SETUP_FOR)))
        .map_err(|e| connect_refusal(&e))?;
    let mut connection = ClientConnection::new(config, ServerName::IpAddress(target.ip.into()))
        .map_err(|_| Refusal::Protocol("the secure connection could not be set up"))?;
    let mut heard = false;
    while connection.is_handshaking() {
        if Instant::now() >= setup_until {
            return Err(Refusal::TimedOut);
        }
        match connection.complete_io(&mut socket) {
            Ok((read, _)) => heard |= read > 0,
            Err(error) => {
                let problem = seen
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .problem
                    .clone();
                return Err(if problem.is_some() {
                    Refusal::OtherCertificate
                } else if closed(error.kind()) && !heard {
                    Refusal::ClosedAtOnce
                } else if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) {
                    Refusal::TimedOut
                } else if error.kind() == ErrorKind::InvalidData || closed(error.kind()) {
                    Refusal::Tls(tls_class(&error))
                } else {
                    Refusal::Unreachable(error.kind().to_string())
                });
            }
        }
    }
    report.tls = match connection.protocol_version() {
        Some(ProtocolVersion::TLSv1_3) => Some("1.3"),
        Some(ProtocolVersion::TLSv1_2) => Some("1.2"),
        _ => None,
    };
    Ok(Link {
        stream: StreamOwned::new(connection, socket),
        pending: Vec::new(),
        setup_until,
    })
}

impl Link {
    fn send(&mut self, bytes: &[u8]) -> Result<(), Refusal> {
        self.stream
            .write_all(bytes)
            .and_then(|()| self.stream.flush())
            .map_err(|error| {
                if closed(error.kind()) {
                    Refusal::Protocol("the camera closed the connection")
                } else if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) {
                    Refusal::TimedOut
                } else {
                    Refusal::Tls(tls_class(&error))
                }
            })
    }

    /// Reads what is there, waiting until `until` at most. A closed connection reads 0.
    pub(super) fn read_some(&mut self, until: Instant, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        self.stream.sock.set_read_timeout(Some(left))?;
        match self.stream.read(buf) {
            Err(error) if closed(error.kind()) => Ok(0),
            other => other,
        }
    }

    /// One RTSP answer, before the stream, to `request`. `gone` is the refusal for a closed
    /// connection. With `stream` (once SETUP is sent), interleaved frames before the answer
    /// are read past and counted there; a few empty lines before it are read past always.
    /// A protocol refusal names the request it waited on.
    fn answer(
        &mut self,
        gone: Refusal,
        request: &'static str,
        stream: Option<&mut Counter<'_>>,
    ) -> Result<Answer, Refusal> {
        self.answer_to(gone, request, stream)
            .map_err(|refusal| match refusal {
                Refusal::Protocol(sentence) => Refusal::InAnswer { request, sentence },
                other => other,
            })
    }

    fn answer_to(
        &mut self,
        gone: Refusal,
        request: &'static str,
        mut stream: Option<&mut Counter<'_>>,
    ) -> Result<Answer, Refusal> {
        let mut chunk = [0u8; 4096];
        let mut blank = 0;
        loop {
            // Empty lines before the status line, a few bytes at most.
            loop {
                let line = if self.pending.starts_with(b"\r\n") {
                    2
                } else if self.pending.first() == Some(&b'\n') {
                    1
                } else {
                    break;
                };
                blank += line;
                if blank > MAX_BLANK_BYTES {
                    return Err(Refusal::NotRtsp {
                        request,
                        what: "blank lines",
                        bytes: blank,
                    });
                }
                self.pending.drain(..line);
            }
            if self.pending.is_empty() || self.pending == b"\r" {
                self.fill(&mut chunk, &gone)?;
                continue;
            }
            if self.pending[0] == b'$' {
                let Some(counter) = stream.as_deref_mut() else {
                    return Err(Refusal::NotRtsp {
                        request,
                        what: "stream data",
                        bytes: self.pending.len(),
                    });
                };
                // An interleaved frame: read whole, counted as received.
                if self.pending.len() < 4 {
                    self.fill(&mut chunk, &gone)?;
                    continue;
                }
                let size = 4 + usize::from(u16::from_be_bytes([self.pending[2], self.pending[3]]));
                while self.pending.len() < size {
                    self.fill(&mut chunk, &gone)?;
                }
                counter.take(&self.pending[..size]);
                self.pending.drain(..size);
                continue;
            }
            if !self.pending.starts_with(b"RTSP/") {
                if b"RTSP/".starts_with(&self.pending) {
                    self.fill(&mut chunk, &gone)?;
                    continue;
                }
                let text = self
                    .pending
                    .iter()
                    .all(|b| (0x20..0x7f).contains(b) || matches!(b, b'\r' | b'\n' | b'\t'));
                return Err(Refusal::NotRtsp {
                    request,
                    what: if text { "other text" } else { "other bytes" },
                    bytes: self.pending.len(),
                });
            }
            if let Some(end) = find(&self.pending, b"\r\n\r\n") {
                let head = parse_head(&self.pending[..end])?;
                let length = head
                    .header("content-length")
                    .map_or(Ok(0), |v| v.trim().parse::<usize>())
                    .map_err(|_| Refusal::Protocol("the camera's answer has a bad length"))?;
                if length > MAX_BODY_BYTES {
                    return Err(Refusal::Protocol("the camera's answer is too long"));
                }
                while self.pending.len() < end + 4 + length {
                    self.fill(&mut chunk, &gone)?;
                }
                let body = self.pending[end + 4..end + 4 + length].to_vec();
                self.pending.drain(..end + 4 + length);
                return Ok(Answer { body, ..head });
            }
            if self.pending.len() > MAX_HEAD_BYTES {
                return Err(Refusal::Protocol("the camera's answer is too long"));
            }
            self.fill(&mut chunk, &gone)?;
        }
    }

    fn fill(&mut self, chunk: &mut [u8], gone: &Refusal) -> Result<(), Refusal> {
        match self.read_some(self.setup_until, chunk) {
            Ok(0) => Err(gone.clone()),
            Ok(read) => {
                self.pending.extend_from_slice(&chunk[..read]);
                Ok(())
            }
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                Err(Refusal::TimedOut)
            }
            Err(error) => Err(Refusal::Tls(tls_class(&error))),
        }
    }

    /// Ends the secure connection (a TLS close alert) and the socket.
    pub(super) fn close(mut self) {
        let _ = self
            .stream
            .sock
            .set_write_timeout(Some(Duration::from_millis(500)));
        self.stream.conn.send_close_notify();
        let _ = self.stream.conn.complete_io(&mut self.stream.sock);
        let _ = self.stream.sock.shutdown(std::net::Shutdown::Both);
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// An RTSP answer.
#[derive(Debug)]
struct Answer {
    code: u16,
    /// Names in lower case.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn headers_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers
            .iter()
            .filter(move |(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

fn parse_head(head: &[u8]) -> Result<Answer, Refusal> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let status = lines.next().unwrap_or_default();
    let mut words = status.split_whitespace();
    if !words.next().is_some_and(|w| w.starts_with("RTSP/")) {
        return Err(Refusal::Protocol("the port does not answer in RTSP"));
    }
    let code = words
        .next()
        .and_then(|w| w.parse::<u16>().ok())
        .ok_or(Refusal::Protocol("the port does not answer in RTSP"))?;
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    Ok(Answer {
        code,
        headers,
        body: Vec::new(),
    })
}

/// Whether a value from the camera may go back into a request header.
fn header_safe(value: &str) -> bool {
    !value.is_empty() && value.len() <= 512 && value.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// A codec name from the camera, cleaned and cut.
fn clean_token(text: &str) -> Option<String> {
    let cleaned: String = text
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '/' | '_' | '-'))
        .take(24)
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// What the SDP description says about its first video track.
#[derive(Debug, Default, PartialEq, Eq)]
struct Described {
    codec: Option<String>,
    size: Option<(u32, u32)>,
    control: Option<String>,
}

fn two_numbers(text: &str, separator: char) -> Option<(u32, u32)> {
    let (a, b) = text.trim().split_once(separator)?;
    let (a, b) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    (a > 0 && b > 0 && a <= 16384 && b <= 16384).then_some((a, b))
}

fn describe(body: &[u8]) -> Described {
    let text = String::from_utf8_lossy(body);
    let mut found = Described::default();
    let mut video = false;
    let mut seen_video = false;
    let mut payload: Option<String> = None;
    for line in text.lines() {
        let line = line.trim_end();
        if let Some(media) = line.strip_prefix("m=") {
            // The first video section only.
            video = media.starts_with("video ") && !seen_video;
            seen_video |= video;
            if video {
                payload = media.split_whitespace().nth(3).map(str::to_owned);
            }
            continue;
        }
        if !video {
            continue;
        }
        if let Some(map) = line.strip_prefix("a=rtpmap:") {
            if let Some((number, codec)) = map.split_once(' ')
                && Some(number.trim()) == payload.as_deref()
            {
                found.codec = clean_token(codec);
            }
        } else if let Some(size) = line.strip_prefix("a=framesize:") {
            if let Some((_, size)) = size.split_once(' ') {
                found.size = found.size.or_else(|| two_numbers(size, '-'));
            }
        } else if let Some(size) = line.strip_prefix("a=x-dimensions:") {
            found.size = found.size.or_else(|| two_numbers(size, ','));
        } else if let Some(control) = line.strip_prefix("a=control:") {
            found.control = Some(control.trim().to_owned());
        }
    }
    found
}

/// The URL of a track: `control` against `base` (RFC 2326 C.1.1).
fn resolve(base: &str, control: &str) -> String {
    if control.starts_with("rtsp://") || control.starts_with("rtsps://") {
        control.to_owned()
    } else if control == "*" || control.is_empty() {
        base.to_owned()
    } else {
        format!(
            "{}/{}",
            base.trim_end_matches('/'),
            control.trim_start_matches('/')
        )
    }
}

/// How the camera asked for the sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Challenge {
    Basic,
    Digest {
        realm: String,
        nonce: String,
        opaque: Option<String>,
        qop: bool,
        /// Whether the challenge named its algorithm (MD5): the answer names it only then,
        /// as common clients do.
        algorithm: bool,
    },
}

/// A challenge's parameters: names in lower case, quoted values unquoted.
type Params = Vec<(String, String)>;

/// The items of a header value, separated by commas outside quoted strings.
fn comma_items(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut item = String::new();
    let (mut quoted, mut escaped) = (false, false);
    for c in value.chars() {
        if escaped {
            item.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' if quoted => {
                item.push(c);
                escaped = true;
            }
            '"' => {
                item.push(c);
                quoted = !quoted;
            }
            ',' if !quoted => items.push(std::mem::take(&mut item)),
            _ => item.push(c),
        }
    }
    items.push(item);
    items
        .into_iter()
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

/// One `name=value` parameter, spaces allowed around `=`; a quoted value is unquoted
/// (RFC 7230 3.2.6).
fn param(text: &str) -> Option<(String, String)> {
    let (name, value) = text.split_once('=')?;
    let name = name.trim();
    if name.is_empty() || name.contains(' ') {
        return None;
    }
    let value = value.trim();
    let value = match value.strip_prefix('"') {
        Some(inner) => {
            let mut out = String::new();
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => out.extend(chars.next()),
                    '"' => break,
                    _ => out.push(c),
                }
            }
            out
        }
        None => value.to_owned(),
    };
    Some((name.to_ascii_lowercase(), value))
}

/// The challenges of the `WWW-Authenticate` values, in order, each its scheme and its
/// parameters. A challenge may have a header line of its own, or several may share one,
/// separated by commas (RFC 7235 4.1): a scheme is a token not followed by `=`.
fn challenges<'a>(values: impl Iterator<Item = &'a str>) -> Vec<(String, Params)> {
    let mut found: Vec<(String, Params)> = Vec::new();
    for value in values {
        for item in comma_items(value) {
            let (head, rest) = item
                .split_once(' ')
                .map_or((item.as_str(), ""), |(head, rest)| (head, rest.trim()));
            if !head.contains('=') && !rest.starts_with('=') {
                found.push((head.to_owned(), param(rest).into_iter().collect()));
            } else if let (Some(last), Some(param)) = (found.last_mut(), param(&item)) {
                last.1.push(param);
            }
        }
    }
    found
}

/// A challenge the camera offered, as the report keeps it: never the realm, the nonce or
/// the opaque value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// `Basic`, `Digest` or `another scheme`.
    pub scheme: &'static str,
    /// Digest's algorithm name, cleaned and cut; `None` when it names none.
    pub algorithm: Option<String>,
    /// Whether Digest offered `qop=auth`.
    pub qop: bool,
    /// Whether Digest said `stale=true`.
    pub stale: bool,
    /// The realm's length in characters, and whether it is plain printable ASCII.
    pub realm: Option<(usize, bool)>,
}

impl Offer {
    fn line(&self) -> String {
        let mut parts = Vec::new();
        if self.scheme == "Digest" {
            parts.push(self.algorithm.as_deref().map_or_else(
                || "algorithm not named".to_owned(),
                |a| format!("algorithm {a}"),
            ));
            parts.push(
                if self.qop {
                    "qop auth offered"
                } else {
                    "no qop auth"
                }
                .to_owned(),
            );
            if self.stale {
                parts.push("stale".to_owned());
            }
        }
        if let Some((length, plain)) = self.realm {
            parts.push(format!(
                "realm of {length} characters, {}",
                if plain {
                    "plain printable ASCII"
                } else {
                    "not plain printable ASCII"
                }
            ));
        }
        if parts.is_empty() {
            self.scheme.to_owned()
        } else {
            format!("{} ({})", self.scheme, parts.join("; "))
        }
    }
}

/// What the report keeps of the challenges (at most eight).
fn offers(offered: &[(String, Params)]) -> Vec<Offer> {
    offered
        .iter()
        .take(8)
        .map(|(scheme, params)| {
            let get = |name: &str| {
                params
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.as_str())
            };
            let scheme = if scheme.eq_ignore_ascii_case("digest") {
                "Digest"
            } else if scheme.eq_ignore_ascii_case("basic") {
                "Basic"
            } else {
                "another scheme"
            };
            Offer {
                scheme,
                algorithm: get("algorithm").and_then(clean_token),
                qop: get("qop").is_some_and(|q| q.split(',').any(|q| q.trim() == "auth")),
                stale: get("stale").is_some_and(|s| s.trim().eq_ignore_ascii_case("true")),
                realm: get("realm").map(|realm| {
                    (
                        realm.chars().count(),
                        realm.bytes().all(|b| (0x20..0x7f).contains(&b)),
                    )
                }),
            }
        })
        .collect()
}

/// One sign-in sent on the RTSP port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInTry {
    /// `Basic` or `Digest`.
    pub scheme: &'static str,
    /// Whether the camera took it (answered anything but 401).
    pub accepted: bool,
    /// For a refused Digest: whether the camera said the nonce was stale.
    pub stale: bool,
    /// For a refused Digest: whether the camera's answer carried another nonce than the
    /// one signed with (never the nonce itself).
    pub new_nonce: Option<bool>,
}

/// The challenge to answer: Digest with MD5 when offered (it does not send the code),
/// else Basic (over the checked TLS connection).
fn choose(offered: &[(String, Params)]) -> Option<Challenge> {
    let mut basic = false;
    for (scheme, params) in offered {
        if scheme.eq_ignore_ascii_case("digest") {
            let get = |name: &str| {
                params
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
            };
            let algorithm = get("algorithm");
            let md5 = algorithm
                .as_deref()
                .is_none_or(|a| a.eq_ignore_ascii_case("md5"));
            let (Some(realm), Some(nonce)) = (get("realm"), get("nonce")) else {
                continue;
            };
            let opaque = get("opaque");
            let quotable = |v: &str| header_safe(v) && !v.contains('"') && !v.contains('\\');
            if !md5
                || ![&realm, &nonce].iter().all(|v| quotable(v))
                || opaque.as_ref().is_some_and(|v| !quotable(v))
            {
                continue;
            }
            let qop = get("qop").is_some_and(|q| q.split(',').any(|q| q.trim() == "auth"));
            return Some(Challenge::Digest {
                realm,
                nonce,
                opaque,
                qop,
                algorithm: algorithm.is_some(),
            });
        }
        basic |= scheme.eq_ignore_ascii_case("basic");
    }
    basic.then_some(Challenge::Basic)
}

fn md5_hex(parts: &[&[u8]]) -> String {
    let mut md5 = Md5::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            md5.update(b":");
        }
        md5.update(part);
    }
    md5.finish()
}

/// The Digest response (RFC 2617 3.2.2), with `qop=auth` when `nc_cnonce` is given.
fn digest(
    user: &str,
    realm: &str,
    password: &str,
    nonce: &str,
    method: &str,
    uri: &str,
    nc_cnonce: Option<(&str, &str)>,
) -> String {
    let ha1 = Zeroizing::new(md5_hex(&[
        user.as_bytes(),
        realm.as_bytes(),
        password.as_bytes(),
    ]));
    let ha2 = md5_hex(&[method.as_bytes(), uri.as_bytes()]);
    match nc_cnonce {
        Some((nc, cnonce)) => md5_hex(&[
            ha1.as_bytes(),
            nonce.as_bytes(),
            nc.as_bytes(),
            cnonce.as_bytes(),
            b"auth",
            ha2.as_bytes(),
        ]),
        None => md5_hex(&[ha1.as_bytes(), nonce.as_bytes(), ha2.as_bytes()]),
    }
}

/// The Digest response without `qop`, for the tests' stand-in camera.
#[doc(hidden)]
pub fn digest_response(
    user: &str,
    realm: &str,
    password: &str,
    nonce: &str,
    method: &str,
    uri: &str,
) -> String {
    digest(user, realm, password, nonce, method, uri, None)
}

fn base64(input: &[u8]) -> Zeroizing<String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Zeroizing::new(String::with_capacity(input.len().div_ceil(3) * 4));
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (index, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                out.push(char::from(TABLE[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A fresh client nonce: not a secret, only different each time.
fn cnonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let digest = Sha256::digest(format!("{nanos}-{}", std::process::id()).as_bytes());
    crate::job::hex(&digest[..8])
}

/// The sign-in for one request.
struct SignIn {
    challenge: Challenge,
    count: u32,
    cnonce: String,
}

impl SignIn {
    fn scheme(&self) -> &'static str {
        match self.challenge {
            Challenge::Basic => "Basic",
            Challenge::Digest { .. } => "Digest",
        }
    }

    /// The `Authorization` value for `method` on `uri`.
    fn header(&mut self, method: &str, uri: &str, code: &AccessCode) -> Zeroizing<String> {
        match &self.challenge {
            Challenge::Basic => {
                let pair = Zeroizing::new(format!("{CAMERA_USER}:{}", code.expose()));
                let encoded = base64(pair.as_bytes());
                Zeroizing::new(format!("Basic {}", encoded.as_str()))
            }
            Challenge::Digest {
                realm,
                nonce,
                opaque,
                qop,
                algorithm,
            } => {
                self.count += 1;
                let nc = format!("{:08x}", self.count);
                let response = digest(
                    CAMERA_USER,
                    realm,
                    code.expose(),
                    nonce,
                    method,
                    uri,
                    qop.then_some((nc.as_str(), self.cnonce.as_str())),
                );
                // Every value in quotes; the algorithm only when the camera named one.
                let mut value = format!(
                    "Digest username=\"{CAMERA_USER}\", realm=\"{realm}\", nonce=\"{nonce}\", \
                     uri=\"{uri}\", response=\"{response}\""
                );
                if *algorithm {
                    value.push_str(", algorithm=MD5");
                }
                if *qop {
                    value.push_str(&format!(", qop=auth, nc={nc}, cnonce=\"{}\"", self.cnonce));
                }
                if let Some(opaque) = opaque {
                    value.push_str(&format!(", opaque=\"{opaque}\""));
                }
                Zeroizing::new(value)
            }
        }
    }
}

fn request(
    method: &str,
    url: &str,
    sequence: u32,
    extra: &[(&str, &str)],
    authorization: Option<&str>,
    agent: &str,
) -> Zeroizing<String> {
    let mut text = Zeroizing::new(format!(
        "{method} {url} RTSP/1.0\r\nCSeq: {sequence}\r\nUser-Agent: {agent}\r\n"
    ));
    for (name, value) in extra {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(value) = authorization {
        text.push_str("Authorization: ");
        text.push_str(value);
        text.push_str("\r\n");
    }
    text.push_str("\r\n");
    text
}

const CLOSED_AFTER_ASKING: Refusal = Refusal::Protocol(
    "the camera closed the connection after asking for the sign-in (this test opens one \
     connection per port)",
);
pub(super) const CLOSED: Refusal = Refusal::Protocol("the camera closed the connection");

/// What the RTSP steps before the stream found.
pub(super) struct Started {
    /// The body of the DESCRIBE answer (SDP).
    pub(super) description: Vec<u8>,
    /// How the session is kept alive, when the camera's SETUP answer names a timeout.
    pub(super) keep_alive: Option<KeepAlive>,
}

/// What keeps a session alive: a signed-in OPTIONS for it, at half the timeout the camera
/// named. Only the held stream ([`super::held`]) sends it.
pub(super) struct KeepAlive {
    /// How long after the last one (or the start) the next is due.
    pub(super) every: Duration,
    url: String,
    session: String,
    sequence: u32,
    sign_in: Option<SignIn>,
    agent: String,
}

impl KeepAlive {
    /// Sends one OPTIONS; its answer comes among the stream's frames ([`whole_answer`]).
    pub(super) fn send(&mut self, link: &mut Link, code: &AccessCode) -> Result<(), Refusal> {
        self.sequence += 1;
        let header = self
            .sign_in
            .as_mut()
            .map(|sign_in| sign_in.header("OPTIONS", &self.url, code));
        link.send(
            request(
                "OPTIONS",
                &self.url,
                self.sequence,
                &[("Session", &self.session)],
                header.as_deref().map(String::as_str),
                &self.agent,
            )
            .as_bytes(),
        )
    }
}

/// The timeout a Session header names, in whole seconds (RFC 2326 12.37); none when it names
/// none or one that cannot be meant (0, or more than a day).
fn session_timeout(header: &str) -> Option<Duration> {
    header
        .split(';')
        .skip(1)
        .filter_map(|part| part.split_once('='))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("timeout"))
        .and_then(|(_, value)| value.trim().parse::<u64>().ok())
        .filter(|seconds| (1..=86_400).contains(seconds))
        .map(Duration::from_secs)
}

/// The RTSP answer at the start of `data`: its status code and its length with its body, or
/// none while it is not whole. Empty lines before it belong to it.
pub(super) fn whole_answer(data: &[u8]) -> Result<Option<(u16, usize)>, Refusal> {
    let blank = data
        .iter()
        .take_while(|b| matches!(b, b'\r' | b'\n'))
        .count();
    let text = &data[blank..];
    let start = text.len().min(5);
    if blank > MAX_BLANK_BYTES || text[..start] != b"RTSP/"[..start] {
        return Err(Refusal::Protocol(
            "the camera's stream is not in interleaved frames",
        ));
    }
    let Some(end) = find(text, b"\r\n\r\n") else {
        return if text.len() > MAX_HEAD_BYTES {
            Err(Refusal::Protocol("the camera's answer is too long"))
        } else {
            Ok(None)
        };
    };
    let head = parse_head(&text[..end])?;
    let length = head
        .header("content-length")
        .map_or(Ok(0), |v| v.trim().parse::<usize>())
        .map_err(|_| Refusal::Protocol("the camera's answer has a bad length"))?;
    if length > MAX_BODY_BYTES {
        return Err(Refusal::Protocol("the camera's answer is too long"));
    }
    let size = end + 4 + length;
    Ok((text.len() >= size).then_some((head.code, blank + size)))
}

/// DESCRIBE (signed in as asked), SETUP of the described video track interleaved on the
/// connection, PLAY: everything before the stream, with `agent` as the User-Agent.
pub(super) fn rtsp_start(
    link: &mut Link,
    target: &CameraTarget,
    code: &AccessCode,
    counter: &mut Counter<'_>,
    report: &mut PortReport,
    agent: &str,
) -> Result<Started, Refusal> {
    let url = format!("rtsps://{}:{}{}", target.ip, target.port, RTSP_PATH);
    let accept = [("Accept", "application/sdp")];
    let mut sequence = 1;
    link.send(request("DESCRIBE", &url, sequence, &accept, None, agent).as_bytes())?;
    let mut answer = link.answer(CLOSED, "DESCRIBE", None)?;
    let mut sign_in = None;
    if answer.code == 401 {
        let offered = challenges(answer.headers_named("www-authenticate"));
        report.offered = offers(&offered);
        let basic_offered = offered
            .iter()
            .any(|(scheme, _)| scheme.eq_ignore_ascii_case("basic"));
        let challenge = choose(&offered).ok_or(Refusal::Protocol(
            "the camera asks for a sign-in this test does not know",
        ))?;
        let mut chosen = SignIn {
            challenge,
            count: 0,
            cnonce: cnonce(),
        };
        loop {
            report.sign_in = Some(chosen.scheme());
            sequence += 1;
            let header = chosen.header("DESCRIBE", &url, code);
            link.send(
                request("DESCRIBE", &url, sequence, &accept, Some(&header), agent).as_bytes(),
            )?;
            drop(header);
            answer = link.answer(CLOSED_AFTER_ASKING, "DESCRIBE", None)?;
            let digest = matches!(chosen.challenge, Challenge::Digest { .. });
            let again =
                (answer.code == 401).then(|| challenges(answer.headers_named("www-authenticate")));
            let stale = digest
                && again.as_ref().is_some_and(|again| {
                    offers(again)
                        .iter()
                        .any(|offer| offer.scheme == "Digest" && offer.stale)
                });
            // The Digest challenge of the refusal, and whether its nonce is another one.
            let renewed = again
                .as_ref()
                .and_then(|again| choose(again))
                .filter(|next| matches!(next, Challenge::Digest { .. }));
            let new_nonce = match (&chosen.challenge, &renewed) {
                (Challenge::Digest { nonce: old, .. }, Some(Challenge::Digest { nonce, .. })) => {
                    Some(nonce != old)
                }
                (Challenge::Digest { .. }, None) if again.is_some() => Some(false),
                _ => None,
            };
            report.tries.push(SignInTry {
                scheme: chosen.scheme(),
                accepted: again.is_none(),
                stale,
                new_nonce,
            });
            if again.is_none() {
                break;
            }
            // At most three tries: Digest again with the camera's new nonce (stale or not),
            // or Basic once after a Digest refused with the same nonce when the camera
            // offered Basic too.
            let next = if report.tries.len() >= MAX_SIGN_INS {
                None
            } else if stale || new_nonce == Some(true) {
                renewed
            } else if digest
                && basic_offered
                && !report.tries.iter().any(|sent| sent.scheme == "Basic")
            {
                Some(Challenge::Basic)
            } else {
                None
            };
            let Some(challenge) = next else {
                report.accepted = Some(false);
                return Err(Refusal::NotAuthorised);
            };
            chosen = SignIn {
                challenge,
                count: 0,
                cnonce: cnonce(),
            };
        }
        sign_in = Some(chosen);
    } else {
        report.sign_in = Some("none asked");
    }
    if answer.code != 200 {
        return Err(Refusal::Answered {
            request: "DESCRIBE",
            code: answer.code,
        });
    }
    if sign_in.is_some() {
        report.accepted = Some(true);
    }
    let described = describe(&answer.body);
    let description = answer.body.clone();
    report.stream = Some("RTSP, described in SDP");
    report.codec = described.codec.clone();
    report.size = described.size;
    let base = answer
        .header("content-base")
        .or_else(|| answer.header("content-location"))
        .filter(|base| base.starts_with("rtsp"))
        .map_or_else(|| url.clone(), str::to_owned);
    let track = resolve(&base, described.control.as_deref().unwrap_or("*"));
    if !header_safe(&base) || !header_safe(&track) || track.contains(' ') || base.contains(' ') {
        return Err(Refusal::Protocol(
            "the camera's description names a track this test does not follow",
        ));
    }

    let mut authorize = |method: &str, uri: &str| {
        sign_in
            .as_mut()
            .map(|sign_in| sign_in.header(method, uri, code))
    };
    sequence += 1;
    let header = authorize("SETUP", &track);
    link.send(
        request(
            "SETUP",
            &track,
            sequence,
            &[("Transport", "RTP/AVP/TCP;unicast;interleaved=0-1")],
            header.as_deref().map(String::as_str),
            agent,
        )
        .as_bytes(),
    )?;
    drop(header);
    let answer = link.answer(CLOSED, "SETUP", Some(&mut *counter))?;
    if answer.code != 200 {
        return Err(Refusal::Answered {
            request: "SETUP",
            code: answer.code,
        });
    }
    report.transport = answer.header("transport").map(transport);
    let timeout = answer.header("session").and_then(session_timeout);
    let session = answer
        .header("session")
        .and_then(|s| s.split(';').next())
        .map(str::trim)
        .filter(|s| header_safe(s) && !s.contains(' '))
        .ok_or(Refusal::Protocol(
            "the camera's SETUP answer has no session this test can use",
        ))?
        .to_owned();
    sequence += 1;
    let header = authorize("PLAY", &base);
    link.send(
        request(
            "PLAY",
            &base,
            sequence,
            &[("Session", &session), ("Range", "npt=0.000-")],
            header.as_deref().map(String::as_str),
            agent,
        )
        .as_bytes(),
    )?;
    drop(header);
    let answer = link.answer(CLOSED, "PLAY", Some(&mut *counter))?;
    if answer.code != 200 {
        return Err(Refusal::Answered {
            request: "PLAY",
            code: answer.code,
        });
    }

    let keep_alive = timeout.map(|timeout| KeepAlive {
        every: timeout / 2,
        url: base,
        session,
        sequence,
        sign_in,
        agent: agent.to_owned(),
    });
    Ok(Started {
        description,
        keep_alive,
    })
}

fn rtsp(
    link: &mut Link,
    target: &CameraTarget,
    code: &AccessCode,
    limits: Limits,
    counter: &mut Counter<'_>,
    report: &mut PortReport,
) -> Result<(), Refusal> {
    rtsp_start(link, target, code, counter, report, USER_AGENT)?;

    // The stream: everything from here on is counted, nothing is written.
    let started = Instant::now();
    let until = started + limits.read_for;
    let leftover = std::mem::take(&mut link.pending);
    if leftover.first() == Some(&b'$') || !counter.frames.counts.is_empty() {
        report.stream = Some("RTSP, described in SDP; RTP carried on the connection");
    }
    counter.take(&leftover);
    let mut buf = vec![0u8; 16 * 1024];
    let mut ended = false;
    while !counter.full() {
        match link.read_some(until, &mut buf) {
            Ok(0) => {
                ended = true;
                break;
            }
            Ok(read) => {
                if counter.bytes == 0 && buf[0] == b'$' {
                    report.stream = Some("RTSP, described in SDP; RTP carried on the connection");
                }
                counter.take(&buf[..read]);
            }
            Err(_) => break,
        }
    }
    report.read_ms = started.elapsed().as_millis() as u64;
    if counter.bytes == 0 {
        return Err(if ended { CLOSED } else { Refusal::NoData });
    }
    if ended {
        return Err(Refusal::Protocol(
            "the camera closed the stream before the reading time was over",
        ));
    }
    Ok(())
}

/// The framed form's sign-in packet.
fn sign_in_packet(code: &AccessCode) -> Zeroizing<Vec<u8>> {
    let mut packet = Zeroizing::new(Vec::with_capacity(80));
    for word in [0x40u32, 0x3000, 0, 0] {
        packet.extend_from_slice(&word.to_le_bytes());
    }
    for field in [CAMERA_USER.as_bytes(), code.expose().as_bytes()] {
        let mut padded = [0u8; 32];
        let length = field.len().min(32);
        padded[..length].copy_from_slice(&field[..length]);
        packet.extend_from_slice(&padded);
        zeroize::Zeroize::zeroize(&mut padded);
    }
    packet
}

/// Follows the framed stream: headers, pictures, and the start of the first picture.
#[derive(Debug, Default)]
struct Pictures {
    head: Vec<u8>,
    left: usize,
    /// The first reply's header, as four little-endian 32-bit words.
    first_head: Option<[u32; 4]>,
    first: Vec<u8>,
    pictures: u32,
    bad: bool,
}

impl Pictures {
    fn feed(&mut self, mut data: &[u8]) {
        while !data.is_empty() && !self.bad {
            if self.left == 0 {
                let take = (16 - self.head.len()).min(data.len());
                self.head.extend_from_slice(&data[..take]);
                data = &data[take..];
                if self.head.len() == 16 {
                    let words: [u32; 4] = std::array::from_fn(|i| {
                        u32::from_le_bytes([
                            self.head[4 * i],
                            self.head[4 * i + 1],
                            self.head[4 * i + 2],
                            self.head[4 * i + 3],
                        ])
                    });
                    if self.first_head.is_none() {
                        self.first_head = Some(words);
                    }
                    let size = words[0] as usize;
                    self.head.clear();
                    if size == 0 || size > MAX_FRAME_BYTES {
                        self.bad = true;
                        return;
                    }
                    self.left = size;
                    self.pictures += 1;
                }
            } else {
                let take = self.left.min(data.len());
                if self.pictures == 1 && self.first.len() < FIRST_PICTURE_BYTES {
                    let room = FIRST_PICTURE_BYTES - self.first.len();
                    self.first.extend_from_slice(&data[..take.min(room)]);
                }
                self.left -= take;
                data = &data[take..];
            }
        }
    }
}

impl Pictures {
    /// The first reply, when it is the camera's error: 8 bytes whose first word is minus one.
    fn error_reply(&self) -> Option<Refusal> {
        let header = self.first_head?;
        if header[0] != 8 || self.first.len() < 8 {
            return None;
        }
        let word = |at: usize| {
            i32::from_le_bytes([
                self.first[at],
                self.first[at + 1],
                self.first[at + 2],
                self.first[at + 3],
            ])
        };
        (word(0) == -1).then(|| Refusal::CameraError {
            header,
            code: [word(0), word(4)],
        })
    }
}

/// The width and height a JPEG states in its frame header (ITU-T T.81 B.2.2).
fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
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
            return (width > 0 && height > 0).then_some((u32::from(width), u32::from(height)));
        }
        if marker == 0xDA {
            return None;
        }
        at += 2 + length;
    }
    None
}

fn frames(
    link: &mut Link,
    code: &AccessCode,
    limits: Limits,
    counter: &mut Counter<'_>,
    report: &mut PortReport,
) -> Result<(), Refusal> {
    link.send(&sign_in_packet(code))?;
    report.sign_in = Some("packet");
    let started = Instant::now();
    let until = started + limits.read_for;
    let mut pictures = Pictures::default();
    let mut buf = vec![0u8; 16 * 1024];
    let mut ended = false;
    while !counter.full() {
        match link.read_some(until, &mut buf) {
            Ok(0) => {
                ended = true;
                break;
            }
            Ok(read) => pictures.feed(counter.take(&buf[..read])),
            Err(_) => break,
        }
    }
    report.read_ms = started.elapsed().as_millis() as u64;
    if counter.bytes == 0 {
        return Err(if ended {
            Refusal::ClosedAfterSignIn
        } else {
            Refusal::NoData
        });
    }
    // The first reply decides what can be said: an error says nothing about the access code.
    if let Some(error) = pictures.error_reply() {
        return Err(error);
    }
    report.accepted = Some(true);
    report.stream = Some("pictures, each after a 16-byte header");
    if pictures.first.starts_with(&[0xFF, 0xD8]) {
        report.codec = Some("JPEG".to_owned());
        report.size = jpeg_size(&pictures.first);
    }
    if pictures.bad {
        return Err(Refusal::Protocol(
            "a picture header gives a size this test does not accept",
        ));
    }
    if ended {
        return Err(Refusal::Protocol(
            "the camera closed the stream before the reading time was over",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_digest_matches_the_rfc_2617_example() {
        let response = digest(
            "Mufasa",
            "testrealm@host.com",
            "Circle Of Life",
            "dcd98b7102dd2f0e8b11d0f600bfb0c093",
            "GET",
            "/dir/index.html",
            Some(("00000001", "0a4f113b")),
        );
        assert_eq!(response, "6629fae49393a05397450978507c4ef1");
    }

    #[test]
    fn base64_matches_rfc_4648() {
        for (plain, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()).as_str(), encoded);
        }
    }

    #[test]
    fn digest_is_chosen_over_basic_and_unsafe_challenges_are_skipped() {
        let both = [
            "Basic realm=\"cam\"",
            "Digest realm=\"cam\", nonce=\"abc123\", qop=\"auth,auth-int\", opaque=\"xyz\"",
        ];
        assert_eq!(
            choose(&challenges(both.into_iter())),
            Some(Challenge::Digest {
                realm: "cam".into(),
                nonce: "abc123".into(),
                opaque: Some("xyz".into()),
                qop: true,
                algorithm: false,
            })
        );
        let sha = [
            "Digest realm=\"cam\", nonce=\"n\", algorithm=SHA-256",
            "Basic realm=\"cam\"",
        ];
        assert_eq!(choose(&challenges(sha.into_iter())), Some(Challenge::Basic));
        let broken = ["Digest realm=\"ca\r\nX: y\", nonce=\"n\""];
        assert_eq!(choose(&challenges(broken.into_iter())), None);
        let escaped = ["Digest realm=\"c\\\\a\", nonce=\"n\""];
        assert_eq!(choose(&challenges(escaped.into_iter())), None);
        assert_eq!(choose(&challenges(["Bearer x"].into_iter())), None);
    }

    #[test]
    fn several_challenges_in_one_line_and_commas_in_quotes_are_read_apart() {
        let one = [
            "Basic realm=\"a, b\", Digest realm=\"cam\", nonce=\"n1\", algorithm=\"MD5\", \
             qop=\"auth,auth-int\"",
        ];
        let found = challenges(one.into_iter());
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0].0, "Basic");
        assert_eq!(found[0].1, vec![("realm".to_owned(), "a, b".to_owned())]);
        assert_eq!(found[1].0, "Digest");
        assert_eq!(
            choose(&found),
            Some(Challenge::Digest {
                realm: "cam".into(),
                nonce: "n1".into(),
                opaque: None,
                qop: true,
                algorithm: true,
            })
        );
        // A scheme without parameters, spaces around `=`, names in any case.
        let spaced = ["Negotiate, DIGEST REALM = \"cam\", NONCE=n2, Algorithm=md5"];
        let found = challenges(spaced.into_iter());
        let schemes: Vec<&str> = found.iter().map(|(scheme, _)| scheme.as_str()).collect();
        assert_eq!(schemes, ["Negotiate", "DIGEST"]);
        assert_eq!(
            choose(&found),
            Some(Challenge::Digest {
                realm: "cam".into(),
                nonce: "n2".into(),
                opaque: None,
                qop: false,
                algorithm: true,
            })
        );
        let offered = offers(&found);
        assert_eq!(offered[0].scheme, "another scheme");
        assert_eq!(offered[1].algorithm.as_deref(), Some("md5"));
    }

    #[test]
    fn what_the_camera_offered_is_told_without_its_realm_nonce_or_opaque() {
        let found = challenges(
            [
                "Digest realm=\"IPC-20P0TEST\", nonce=\"s3cretnonce\", opaque=\"0paque\", \
                 algorithm=MD5, qop=\"auth\", stale=TRUE",
                "Basic realm=\"IPC-20P0TEST\"",
            ]
            .into_iter(),
        );
        let mut report = PortReport::new(322, Form::Rtsp);
        report.offered = offers(&found);
        report.tries = vec![
            SignInTry {
                scheme: "Digest",
                accepted: false,
                stale: true,
                new_nonce: Some(true),
            },
            SignInTry {
                scheme: "Basic",
                accepted: true,
                stale: false,
                new_nonce: None,
            },
        ];
        let text = report.lines().join("\n");
        assert!(
            text.contains(
                "camera offered: Digest (algorithm MD5; qop auth offered; stale; realm of 12 \
                 characters, plain printable ASCII), Basic (realm of 12 characters, plain \
                 printable ASCII)"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "sign-in try 1: Digest, not accepted, the camera said stale, the camera sent a \
                 new nonce"
            ),
            "{text}"
        );
        assert!(text.contains("sign-in try 2: Basic, accepted"), "{text}");
        for hidden in ["IPC-20P0TEST", "s3cretnonce", "0paque"] {
            assert!(!text.contains(hidden), "{hidden} in {text}");
        }
    }

    #[test]
    fn the_description_gives_codec_size_and_track() {
        let sdp = b"v=0\r\no=- 1 1 IN IP4 0.0.0.0\r\ns=Stream\r\nm=audio 0 RTP/AVP 97\r\n\
                    a=rtpmap:97 MPEG4-GENERIC/48000\r\na=control:track2\r\n\
                    m=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\n\
                    a=framesize:96 1920-1080\r\na=control:track1\r\n";
        assert_eq!(
            describe(sdp),
            Described {
                codec: Some("H264/90000".into()),
                size: Some((1920, 1080)),
                control: Some("track1".into()),
            }
        );
        assert_eq!(
            resolve("rtsps://h:322/streaming/live/1/", "track1"),
            "rtsps://h:322/streaming/live/1/track1"
        );
        assert_eq!(resolve("rtsps://h:322/s", "*"), "rtsps://h:322/s");
        assert_eq!(
            describe(b"m=video 0 RTP/AVP 96\r\na=rtpmap:96 H\x1b[31m264/90000\r\n").codec,
            Some("H31m264/90000".into())
        );
    }

    #[test]
    fn the_sign_in_packet_has_the_documented_layout() {
        let code = AccessCode::new("t3stc0de".to_owned()).unwrap();
        let packet = sign_in_packet(&code);
        assert_eq!(packet.len(), 80);
        assert_eq!(&packet[0..4], &0x40u32.to_le_bytes());
        assert_eq!(&packet[4..8], &0x3000u32.to_le_bytes());
        assert_eq!(&packet[8..16], &[0u8; 8]);
        assert_eq!(&packet[16..20], b"bblp");
        assert!(packet[20..48].iter().all(|b| *b == 0));
        assert_eq!(&packet[48..56], b"t3stc0de");
        assert!(packet[56..80].iter().all(|b| *b == 0));
    }

    #[test]
    fn a_jpeg_frame_header_gives_its_size_and_pictures_are_followed() {
        // SOI, an APP0 of 4 bytes, SOF0 for 1280x720.
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x02,
            0xD0, 0x05, 0x00, 0x03, 0xFF, 0xD9,
        ];
        assert_eq!(jpeg_size(&jpeg), Some((1280, 720)));
        assert_eq!(jpeg_size(b"not a picture"), None);
        let mut stream = Vec::new();
        for _ in 0..3 {
            stream.extend_from_slice(&(jpeg.len() as u32).to_le_bytes());
            stream.extend_from_slice(&[0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
            stream.extend_from_slice(&jpeg);
        }
        let mut pictures = Pictures::default();
        for piece in stream.chunks(7) {
            pictures.feed(piece);
        }
        assert_eq!(pictures.pictures, 3);
        assert_eq!(pictures.first, jpeg);
        assert!(!pictures.bad);
        let mut huge = Pictures::default();
        huge.feed(&[0xFF, 0xFF, 0xFF, 0x7F, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(huge.bad);
    }

    #[test]
    fn a_first_reply_of_minus_one_is_the_cameras_error_and_a_picture_is_not() {
        // Invented words: an 8-byte reply whose first word is minus one, fed in small pieces.
        let mut reply = Vec::new();
        for word in [8u32, 0x0001_0203, 0, 4] {
            reply.extend_from_slice(&word.to_le_bytes());
        }
        reply.extend_from_slice(&(-1i32).to_le_bytes());
        reply.extend_from_slice(&7i32.to_le_bytes());
        let mut pictures = Pictures::default();
        for piece in reply.chunks(5) {
            pictures.feed(piece);
        }
        assert_eq!(
            pictures.error_reply(),
            Some(Refusal::CameraError {
                header: [8, 0x0001_0203, 0, 4],
                code: [-1, 7],
            })
        );

        // The same size with another first word, a longer reply, and a cut reply are not.
        for (size, first, take) in [(8u32, 0i32, 24usize), (12, -1, 28), (8, -1, 20)] {
            let mut other = size.to_le_bytes().to_vec();
            other.extend_from_slice(&[0; 12]);
            other.extend_from_slice(&first.to_le_bytes());
            other.resize(16 + size as usize, 0);
            let mut pictures = Pictures::default();
            pictures.feed(&other[..take]);
            assert_eq!(pictures.error_reply(), None, "{size} {first} {take}");
        }
    }

    #[test]
    fn the_cameras_error_is_printed_as_numbers_and_claims_nothing_about_the_code() {
        let mut report = PortReport::new(6000, Form::Frames);
        report.connected = true;
        report.tls = Some("1.3");
        report.sign_in = Some("packet");
        report.bytes = 24;
        report.refusal = Some(Refusal::CameraError {
            header: [8, 0x0001_0203, 0, 4],
            code: [-1, 7],
        });
        let text = report.lines().join("\n");
        assert!(
            text.contains(
                "stopped: the camera answered with an error: code words -1 and 7 (header words 8, \
                 66051, 0, 4)"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "hint: live view on the local network may be switched off on the printer"
            ),
            "{text}"
        );
        assert!(
            text.contains("access code: cannot be told (sign-in: packet)"),
            "{text}"
        );
        assert!(!text.contains("accepted"), "{text}");
        assert!(!text.contains("stream:"), "{text}");
        // Every line, exactly: nothing more is said than these.
        assert_eq!(
            report.lines(),
            [
                "port 6000 (framed pictures over TLS)",
                "  connection: opened",
                "  TLS 1.3, with the linked printer's certificate",
                "  access code: cannot be told (sign-in: packet)",
                "  received: 24 bytes in 0.0 s",
                "  stopped: the camera answered with an error: code words -1 and 7 (header words \
                 8, 66051, 0, 4)",
                "  hint: live view on the local network may be switched off on the printer",
            ]
        );
    }

    #[test]
    fn limits_are_held_to_the_caps() {
        let held = Limits {
            connect_for: Duration::from_secs(60),
            read_for: Duration::from_secs(60),
            max_bytes: usize::MAX,
        }
        .held();
        assert_eq!(held.connect_for, Duration::from_secs(5));
        assert_eq!(held.read_for, MAX_READ_FOR);
        assert_eq!(held.max_bytes, MAX_BYTES);
    }

    #[test]
    fn the_report_names_no_address_serial_or_code() {
        let mut report = PortReport::new(322, Form::Rtsp);
        report.connected = true;
        report.tls = Some("1.2");
        report.sign_in = Some("Digest");
        report.accepted = Some(true);
        report.stream = Some("RTSP, described in SDP");
        report.codec = Some("H264/90000".into());
        report.bytes = 1234;
        report.read_ms = 5000;
        let text = report.lines().join("\n");
        assert!(text.contains("port 322 (RTSP over TLS)"), "{text}");
        assert!(
            text.contains("access code: accepted (sign-in: Digest)"),
            "{text}"
        );
        assert!(text.contains("received: 1234 bytes in 5.0 s"), "{text}");
        for refusal in [
            Refusal::Refused,
            Refusal::ClosedAtOnce,
            Refusal::OtherCertificate,
            Refusal::NotAuthorised,
            Refusal::ClosedAfterSignIn,
            Refusal::Answered {
                request: "PLAY",
                code: 454,
            },
        ] {
            assert!(!refusal.line().is_empty());
        }
    }
}

#[cfg(test)]
mod frame_tests {
    use super::*;

    #[test]
    fn frames_are_counted_per_channel_until_the_data_is_not_framed() {
        let mut frames = Frames::default();
        let data = [b'$', 0, 0, 2, 7, 7, b'$', 1, 0, 1, 9, b'$', 0, 0, 0];
        // Fed in pieces, split inside a head and inside data.
        frames.feed(&data[..2]);
        frames.feed(&data[2..5]);
        frames.feed(&data[5..]);
        assert_eq!(frames.counts.get(&0), Some(&2));
        assert_eq!(frames.counts.get(&1), Some(&1));
        assert!(!frames.lost);
        frames.feed(b"RTSP/1.0 200 OK");
        assert!(frames.lost);
        frames.feed(&[b'$', 0, 0, 0]);
        assert_eq!(frames.counts.get(&0), Some(&2), "nothing counted once lost");
    }

    #[test]
    fn the_transport_is_told_as_fixed_facts() {
        assert_eq!(
            transport("RTP/AVP/TCP;unicast;interleaved=0-1;ssrc=1234"),
            Transport {
                interleaved: true,
                channels: Some((0, 1))
            }
        );
        assert_eq!(
            transport("RTP/AVP;unicast;client_port=5000-5001"),
            Transport {
                interleaved: false,
                channels: None
            }
        );
        let mut report = PortReport::new(322, Form::Rtsp);
        report.transport = Some(transport("RTP/AVP/TCP;interleaved=2-3"));
        report.frames = vec![(2, 40), (3, 1)];
        report.unframed = true;
        report.refusal = Some(Refusal::NotRtsp {
            request: "PLAY",
            what: "other text",
            bytes: 17,
        });
        let text = report.lines().join("\n");
        assert!(
            text.contains("transport: interleaved on the connection, channels 2 and 3"),
            "{text}"
        );
        assert!(
            text.contains("interleaved frames: channel 2: 40; channel 3: 1"),
            "{text}"
        );
        assert!(
            text.contains("then data that was not in interleaved frames"),
            "{text}"
        );
        assert!(
            text.contains(
                "the answer to PLAY is not RTSP: other text came instead (17 bytes had arrived)"
            ),
            "{text}"
        );
        let waited = Refusal::InAnswer {
            request: "SETUP",
            sentence: "the camera closed the connection",
        };
        assert_eq!(
            waited.line(),
            "the camera closed the connection, while waiting for the answer to SETUP"
        );
    }
}
