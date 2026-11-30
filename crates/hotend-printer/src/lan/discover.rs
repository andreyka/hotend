//! Printer discovery, the listening side: receive printers' announcements for a short,
//! bounded time and turn them into suggestions. It never sends anything.
//!
//! Guarantees:
//! - **Receive only.** [`open_listener`] binds a UDP socket and [`listen`] only reads from
//!   it: there is no code path that sends a datagram, answers a search or joins anything.
//!   Address reuse is set on the socket. On Linux that lets another program share the port
//!   only when it set address reuse too; when it did not, the bind fails and the caller says
//!   the port is busy. Broadcasts reach every socket that shares the port; a unicast datagram
//!   reaches one of them.
//! - **Bounded in time.** One call listens until its deadline, at most [`MAX_WINDOW`] after
//!   it starts, and returns then: the socket is polled for the time that is left and the
//!   deadline is checked after every wake-up, so datagrams that keep arriving (or that the
//!   kernel throws away, such as ones with a bad checksum) cannot stretch the window.
//!   Nothing listens in the background: a window opens when a person asks (`hotend printer
//!   discover`) and closes when the call returns.
//! - **Bounded in work.** Datagrams that do not even start like an announcement are counted
//!   and dropped without being parsed, and they do not end the window. At most
//!   [`MAX_DATAGRAMS`] are parsed; past that every datagram is dropped and the result says it
//!   was cut short (`truncated`). At most [`MAX_PRINTERS`] printers and [`MAX_ADDRESSES`]
//!   addresses a printer are kept, and leaving one out also sets `truncated`.
//! - **Hostile input.** Each datagram goes through [`parse_announcement`] (size cap, text
//!   cleaned). Dropped without a word: anything that is not an announcement of this printer
//!   family, an announcement whose `Location` is not the address the datagram came from, and
//!   one from an address the status listener would not connect to (a private IPv4 address;
//!   loopback only when the caller allows it, as the tests do).
//! - **A suggestion, not a trust decision.** An announcement is an unauthenticated claim:
//!   any device on the network can send one. A serial announced from more than one address,
//!   and an address that announced more than one serial, carry a warning. Nothing is chosen in
//!   advance: a person always picks. A look is `noisy` when the kernel dropped datagrams for
//!   the socket or more than [`NOISY_UNUSABLE`] unusable ones arrived: a printer may then have
//!   been missed. Where the kernel's count cannot be read (no or an unreadable
//!   `/proc/net/udp`, the socket not in it, any system but Linux) the look says so
//!   (`drops_unknown`): that is not known to be quiet. A look whose socket failed (it could
//!   not be made non-blocking, waiting on it failed, or three receives in a row failed) stops
//!   before its deadline and says so (`ended_early`). Nothing is stored
//!   here; pairing still checks the printer's TLS certificate before the access code is
//!   sent, and the person should compare the address and serial with the printer's own
//!   network screen once (a printer pinned on first use after a spoofed announcement could
//!   otherwise be the one that collects the code).
//! - Names and model codes are untrusted text: control and format characters (bidirectional
//!   overrides, zero-width characters, line separators, tag characters) are removed
//!   ([`clean_untrusted_text`]) and they are cut to [`MAX_NAME_CHARS`] and
//!   [`MAX_MODEL_CHARS`]; render them as text only.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use serde::Serialize;

pub use crate::discovery::clean_untrusted_text;
use crate::discovery::{MAX_DATAGRAM_BYTES, parse_announcement};
use crate::ident::Serial;
use crate::profile::PrinterProfile;

/// The longest one listening window may be.
pub const MAX_WINDOW: Duration = Duration::from_secs(30);
/// The most datagrams one window parses (datagrams that do not start like an announcement
/// are dropped unparsed and do not count).
pub const MAX_DATAGRAMS: usize = 512;
/// The most distinct printers one window keeps.
pub const MAX_PRINTERS: usize = 16;
/// The most addresses kept for one serial.
pub const MAX_ADDRESSES: usize = 4;
/// Longest printer name kept, in characters.
pub const MAX_NAME_CHARS: usize = 64;
/// Longest model code kept, in characters.
pub const MAX_MODEL_CHARS: usize = 16;

/// What one listening window may take; each is cut to its maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscoverLimits {
    pub window: Duration,
    /// Datagrams parsed at most.
    pub datagrams: usize,
    pub printers: usize,
    /// Whether announcements from loopback count (tests); otherwise only private IPv4
    /// addresses do, as for the status listener.
    pub allow_loopback: bool,
}

impl Default for DiscoverLimits {
    fn default() -> Self {
        Self {
            window: Duration::from_secs(5),
            datagrams: MAX_DATAGRAMS,
            printers: MAX_PRINTERS,
            allow_loopback: false,
        }
    }
}

impl DiscoverLimits {
    fn bounded(self) -> Self {
        Self {
            window: self.window.min(MAX_WINDOW),
            datagrams: self.datagrams.min(MAX_DATAGRAMS),
            printers: self.printers.min(MAX_PRINTERS),
            allow_loopback: self.allow_loopback,
        }
    }

    fn accepts(&self, source: IpAddr) -> bool {
        match source {
            IpAddr::V4(ip) => ip.is_private() || (self.allow_loopback && ip.is_loopback()),
            IpAddr::V6(_) => false,
        }
    }
}

/// A printer offered to the person to pair with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    /// The serial the announcement claims.
    pub serial: Serial,
    /// The addresses it was announced from in the window, first seen first; at most
    /// [`MAX_ADDRESSES`] (an address left out sets `truncated` on the result).
    pub addresses: Vec<IpAddr>,
    pub model_code: Option<String>,
    pub name: Option<String>,
    /// `lan` or `cloud`, as announced.
    pub connect_mode: Option<String>,
    /// `free` or `occupied`, as announced.
    pub bind_state: Option<String>,
    /// Why this suggestion should not be taken on trust, when there is a reason.
    pub warning: Option<String>,
}

/// What one listening window found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct Discovered {
    pub printers: Vec<Suggestion>,
    /// Datagrams that arrived.
    pub received: usize,
    /// Datagrams dropped: not an announcement of this family, too large, from an address
    /// other than the one they claim or not on the person's network, or past the parse limit.
    pub dropped: usize,
    /// Whether a limit left something out: datagrams past the parse limit, a printer past
    /// the printer limit or an address past the address limit.
    pub truncated: bool,
    /// Whether the look was noisy: the kernel dropped datagrams for the socket (Linux), or
    /// more than [`NOISY_UNUSABLE`] unusable datagrams arrived. A printer may have been
    /// missed.
    pub noisy: bool,
    /// Whether the kernel's count of datagrams it dropped for the socket could not be read
    /// (Linux `/proc/net/udp` missing or unreadable, the socket not in it, or another
    /// system): a look that is not `noisy` is then not known to be quiet either.
    pub drops_unknown: bool,
    /// Whether the look stopped before its deadline because its socket failed: it could not
    /// be made non-blocking, waiting on it failed, or [`MAX_ERRORS_IN_A_ROW`] receives in a
    /// row failed. A printer may have been missed.
    pub ended_early: bool,
}

/// More unusable datagrams than this in one look make it `noisy` (a design choice: a quiet
/// network sends a printer's look a handful at most).
pub const NOISY_UNUSABLE: usize = 16;
/// After this many receive errors in a row the look ends (a socket that keeps failing).
const MAX_ERRORS_IN_A_ROW: u32 = 3;

/// The warning on a serial announced from more than one address.
pub const TWO_ADDRESSES: &str = "this serial was announced from more than one address, and at \
     most one of them is the printer: compare the address with the printer's network screen \
     before choosing";
/// The warning on printers announced from one address that announced more than one serial.
pub const SHARED_ADDRESS: &str = "the address of this printer also announced another serial, so \
     at most one of them is real: compare the serial with the printer's network screen before \
     choosing";

/// Binds the discovery socket at `bind` with address reuse on (see the module documentation
/// for what that shares). Receive only: nothing is ever sent from it.
pub fn open_listener(bind: SocketAddr) -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};

    let socket = Socket::new(Domain::for_address(bind), Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.bind(&bind.into())?;
    Ok(socket.into())
}

/// How many datagrams the kernel dropped for `socket` (its receive queue was full), on Linux
/// from `/proc/net/udp` by the socket's inode; `None` where that cannot be read.
#[cfg(target_os = "linux")]
fn kernel_drops(socket: &UdpSocket) -> Option<u64> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::MetadataExt;

    let inode = std::fs::metadata(format!("/proc/self/fd/{}", socket.as_raw_fd()))
        .ok()?
        .ino()
        .to_string();
    let tables =
        ["/proc/net/udp", "/proc/net/udp6"].map(|table| std::fs::read_to_string(table).ok());
    drops_in_tables(&tables, &inode)
}

/// The drop count of the socket with `inode` in the kernel's UDP tables as read (`None`: the
/// table could not be read); `None` when no table that was read lists the socket.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn drops_in_tables(tables: &[Option<String>], inode: &str) -> Option<u64> {
    tables.iter().flatten().find_map(|text| {
        text.lines().skip(1).find_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            (fields.get(9) == Some(&inode))
                .then(|| fields.last()?.parse().ok())
                .flatten()
        })
    })
}

/// Whether the kernel dropped datagrams between two readings of its count: `None` (unknown)
/// when either reading is missing or the count went down, never "no" for want of a reading.
fn dropped_between(before: Option<u64>, after: Option<u64>) -> Option<bool> {
    match (before, after) {
        (Some(before), Some(after)) if after >= before => Some(after > before),
        _ => None,
    }
}

#[cfg(not(target_os = "linux"))]
fn kernel_drops(_socket: &UdpSocket) -> Option<u64> {
    None
}

/// Whether a datagram starts like an announcement at all (an SSDP `NOTIFY` or a search
/// response); anything else is dropped without being parsed.
fn looks_like_an_announcement(datagram: &[u8]) -> bool {
    datagram.starts_with(b"NOTIFY * HTTP/1.1") || datagram.starts_with(b"HTTP/1.1 200")
}

/// Waits until a datagram can be read or `wait` has passed; `false` when it passed (or the
/// wait was interrupted: the caller checks its deadline again).
#[cfg(unix)]
fn readable(socket: &UdpSocket, wait: Duration) -> io::Result<bool> {
    use std::os::fd::AsRawFd;

    // Rounded up, so that a wait below a millisecond does not spin.
    let millis = i32::try_from(wait.as_micros().div_ceil(1000)).unwrap_or(i32::MAX);
    let mut poll = libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `poll` points at one valid `pollfd` for the duration of the call.
    let ready = unsafe { libc::poll(&raw mut poll, 1, millis) };
    match ready {
        0 => Ok(false),
        n if n > 0 => Ok(true),
        _ => {
            let error = io::Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                Ok(false)
            } else {
                Err(error)
            }
        }
    }
}

#[cfg(not(unix))]
fn readable(socket: &UdpSocket, wait: Duration) -> io::Result<bool> {
    socket.set_nonblocking(false)?;
    socket.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
    let mut byte = [0u8; 1];
    let result = match socket.peek_from(&mut byte) {
        Ok(_) => Ok(true),
        Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            Ok(false)
        }
        // A datagram larger than the buffer is still a datagram to read.
        Err(_) => Ok(true),
    };
    socket.set_nonblocking(true)?;
    result
}

/// Reads announcements from `socket` until the window's deadline and returns the
/// suggestions.
pub fn listen(socket: &UdpSocket, profile: &PrinterProfile, limits: DiscoverLimits) -> Discovered {
    let limits = limits.bounded();
    let deadline = Instant::now() + limits.window;
    let mut found = Discovered::default();
    let mut parsed = 0usize;
    let mut by_serial: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_source: BTreeMap<IpAddr, BTreeSet<String>> = BTreeMap::new();
    // One byte more than the parser takes, so that a datagram that is too large is seen to be.
    let mut buffer = vec![0u8; MAX_DATAGRAM_BYTES + 1];
    if socket.set_nonblocking(true).is_err() {
        found.ended_early = true;
        return found;
    }
    let drops_before = kernel_drops(socket);
    let mut errors_in_a_row = 0u32;
    'window: loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        match readable(socket, deadline - now) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(_) => {
                found.ended_early = true;
                break;
            }
        }
        // Everything that is waiting, as long as the window lasts. The deadline check here is
        // what bounds a continuous flood: a sender that keeps the queue full would otherwise
        // never let `recv_from` report WouldBlock, and the look would not end. No loopback
        // test can show it: on loopback this loop drains datagrams faster than test senders
        // write them, so the queue empties and WouldBlock ends the drain first, with or
        // without this check (`a_flood_from_many_senders...` passes either way).
        while Instant::now() < deadline {
            let (length, source) = match socket.recv_from(&mut buffer) {
                Ok(read) => {
                    errors_in_a_row = 0;
                    read
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => continue 'window,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                // A datagram larger than the buffer (Windows reports it as an error): dropped.
                // A socket that keeps failing ends the look instead of spinning to the deadline.
                Err(_) => {
                    found.received += 1;
                    found.dropped += 1;
                    errors_in_a_row += 1;
                    if errors_in_a_row >= MAX_ERRORS_IN_A_ROW {
                        found.ended_early = true;
                        break 'window;
                    }
                    continue;
                }
            };
            found.received += 1;
            let datagram = &buffer[..length];
            // Only a sender on the person's network can use up the parse budget.
            if !limits.accepts(source.ip()) || !looks_like_an_announcement(datagram) {
                found.dropped += 1;
                continue;
            }
            if parsed >= limits.datagrams {
                found.dropped += 1;
                found.truncated = true;
                continue;
            }
            parsed += 1;
            let Ok(announcement) = parse_announcement(datagram, profile) else {
                found.dropped += 1;
                continue;
            };
            // An announcement names its own address; one sent from another is refused, and
            // so is one from an address the status listener would not connect to.
            if announcement.address != source.ip() {
                found.dropped += 1;
                continue;
            }
            let key = announcement.serial.as_str().to_owned();
            by_source
                .entry(announcement.address)
                .or_default()
                .insert(key.clone());
            if let Some(&index) = by_serial.get(&key) {
                let printer = &mut found.printers[index];
                if !printer.addresses.contains(&announcement.address) {
                    if printer.addresses.len() < MAX_ADDRESSES {
                        printer.addresses.push(announcement.address);
                    } else {
                        found.truncated = true;
                    }
                }
                continue;
            }
            if found.printers.len() >= limits.printers {
                found.truncated = true;
                continue;
            }
            by_serial.insert(key, found.printers.len());
            found.printers.push(Suggestion {
                serial: announcement.serial,
                addresses: vec![announcement.address],
                model_code: announcement
                    .model_code
                    .map(|text| cut(&text, MAX_MODEL_CHARS)),
                name: announcement.name.map(|text| cut(&text, MAX_NAME_CHARS)),
                connect_mode: announcement
                    .connect_mode
                    .map(|text| cut(&text, MAX_MODEL_CHARS)),
                bind_state: announcement
                    .bind_state
                    .map(|text| cut(&text, MAX_MODEL_CHARS)),
                warning: None,
            });
        }
        break;
    }
    let shared: BTreeSet<String> = by_source
        .values()
        .filter(|serials| serials.len() > 1)
        .flatten()
        .cloned()
        .collect();
    for printer in &mut found.printers {
        if printer.addresses.len() > 1 {
            printer.warning = Some(TWO_ADDRESSES.to_owned());
        } else if shared.contains(printer.serial.as_str()) {
            printer.warning = Some(SHARED_ADDRESS.to_owned());
        }
    }
    let kernel_dropped = dropped_between(drops_before, kernel_drops(socket));
    found.noisy = kernel_dropped == Some(true) || found.dropped > NOISY_UNUSABLE;
    found.drops_unknown = kernel_dropped.is_none();
    found
}

fn cut(text: &str, chars: usize) -> String {
    clean_untrusted_text(text).chars().take(chars).collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::profile::Profiles;
    use std::net::Ipv4Addr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn x2d() -> PrinterProfile {
        Profiles::builtin().unwrap().printer("bambu-x2d").unwrap()
    }

    const SERIAL: &str = "20P0AB123456789";
    /// The test windows (ms) and how much later a look may end under load: wide on purpose,
    /// since a test machine can be busy (the deadline itself is exact).
    const WINDOW: u64 = 400;
    const SLACK: u64 = 400;

    /// A made-up announcement of a printer at `location` with `serial`.
    fn notify(location: &str, serial: &str, name: &str) -> String {
        format!(
            "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nLocation: {location}\r\n\
             NT: urn:bambulab-com:device:3dprinter:1\r\nUSN: {serial}\r\n\
             DevModel.bambu.com: N6\r\nDevName.bambu.com: {name}\r\n\
             DevConnect.bambu.com: lan\r\nDevBind.bambu.com: free\r\n\r\n"
        )
    }

    /// A listener on loopback, on a port of the system's choosing: never the LAN.
    fn loopback() -> (UdpSocket, SocketAddr) {
        let socket = open_listener(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).unwrap();
        let at = socket.local_addr().unwrap();
        (socket, at)
    }

    /// Sends `datagrams` to `to` from a loopback address of its own (127.0.0.x).
    fn send_from(from: Ipv4Addr, to: SocketAddr, datagrams: &[Vec<u8>]) {
        let sender = UdpSocket::bind((from, 0)).unwrap();
        for datagram in datagrams {
            sender.send_to(datagram, to).unwrap();
        }
    }

    fn local(last: u8) -> Ipv4Addr {
        Ipv4Addr::new(127, 0, 0, last)
    }

    fn announce(to: SocketAddr, last: u8, serial: &str, name: &str) {
        let at = local(last);
        send_from(
            at,
            to,
            &[notify(&at.to_string(), serial, name).into_bytes()],
        );
    }

    /// A window of `window_ms` that counts loopback announcements, as the tests need.
    fn short(window_ms: u64) -> DiscoverLimits {
        DiscoverLimits {
            window: Duration::from_millis(window_ms),
            allow_loopback: true,
            ..DiscoverLimits::default()
        }
    }

    /// Junk sent from a thread at a steady pace while a look runs, until `stop`.
    fn junk_while(
        to: SocketAddr,
        every: Duration,
        stop: Arc<AtomicBool>,
    ) -> std::thread::JoinHandle<usize> {
        std::thread::spawn(move || {
            let sender = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let mut sent = 0;
            while !stop.load(Ordering::Relaxed) {
                if sender.send_to(b"x", to).is_ok() {
                    sent += 1;
                }
                if !every.is_zero() {
                    std::thread::sleep(every);
                }
            }
            sent
        })
    }

    #[test]
    fn a_valid_announcement_is_one_suggestion_and_a_person_picks() {
        let (socket, at) = loopback();
        let one = notify("127.0.0.1", SERIAL, "Workshop X2D");
        send_from(local(1), at, &[one.clone().into_bytes(), one.into_bytes()]);
        let found = listen(&socket, &x2d(), short(WINDOW));
        assert_eq!((found.received, found.dropped), (2, 0));
        assert_eq!(found.printers.len(), 1, "{found:?}");
        let printer = &found.printers[0];
        assert_eq!(printer.serial.as_str(), SERIAL);
        assert_eq!(printer.addresses, vec![IpAddr::from(local(1))]);
        assert_eq!(printer.model_code.as_deref(), Some("N6"));
        assert_eq!(printer.name.as_deref(), Some("Workshop X2D"));
        assert_eq!(printer.warning, None);
        assert!(!found.truncated && !found.noisy);
        assert_eq!(found.drops_unknown, !cfg!(target_os = "linux"));
        assert!(!found.ended_early);
        // Nothing is chosen in advance: the result has no such field.
        assert!(
            serde_json::to_value(&found).unwrap()["printers"][0]
                .get("preselect")
                .is_none()
        );
    }

    #[test]
    fn oversize_foreign_and_misaddressed_datagrams_are_dropped_silently() {
        let (socket, at) = loopback();
        let oversize = {
            let mut text = notify("127.0.0.1", SERIAL, "Big").into_bytes();
            text.resize(MAX_DATAGRAM_BYTES + 1, b' ');
            text
        };
        let other_service = notify("127.0.0.1", SERIAL, "TV")
            .replace("3dprinter", "mediaserver")
            .into_bytes();
        // Claims a LAN address but comes from loopback: not the printer it names.
        let wrong_source = notify("192.168.1.50", SERIAL, "Spoof").into_bytes();
        let not_ssdp = b"GET / HTTP/1.1\r\n\r\n".to_vec();
        send_from(
            local(1),
            at,
            &[oversize, other_service, wrong_source, not_ssdp],
        );
        let found = listen(&socket, &x2d(), short(WINDOW));
        assert_eq!((found.received, found.dropped), (4, 4));
        assert!(found.printers.is_empty(), "{found:?}");
        assert!(!found.noisy, "four unusable datagrams are not noise");
    }

    #[test]
    fn only_addresses_the_status_listener_accepts_are_suggested() {
        let (socket, at) = loopback();
        announce(at, 1, SERIAL, "Loop");
        let strict = DiscoverLimits {
            allow_loopback: false,
            ..short(WINDOW)
        };
        let found = listen(&socket, &x2d(), strict);
        assert_eq!((found.received, found.dropped), (1, 1));
        assert!(found.printers.is_empty());
        assert!(strict.accepts("192.168.1.50".parse().unwrap()));
        assert!(strict.accepts("10.0.0.7".parse().unwrap()));
        assert!(!strict.accepts("8.8.8.8".parse().unwrap()));
        assert!(!strict.accepts("127.0.0.1".parse().unwrap()));
        assert!(!strict.accepts("fe80::1".parse().unwrap()));
    }

    #[test]
    fn a_sender_off_the_network_does_not_use_up_the_parse_budget() {
        // Announcements from loopback, not allowed here, do not count against the parse
        // limit: nothing is cut short.
        let (socket, at) = loopback();
        let many: Vec<Vec<u8>> = (0..8)
            .map(|_| notify("127.0.0.1", SERIAL, "Loop").into_bytes())
            .collect();
        send_from(local(1), at, &many);
        let found = listen(
            &socket,
            &x2d(),
            DiscoverLimits {
                allow_loopback: false,
                datagrams: 3,
                ..short(WINDOW)
            },
        );
        assert_eq!((found.received, found.dropped), (8, 8));
        assert!(!found.truncated, "{found:?}");
    }

    #[test]
    fn one_serial_from_two_addresses_is_shown_with_both_and_a_warning() {
        let (socket, at) = loopback();
        announce(at, 1, SERIAL, "Real");
        announce(at, 2, SERIAL, "Spoof");
        let found = listen(&socket, &x2d(), short(WINDOW));
        assert_eq!(found.printers.len(), 1, "{found:?}");
        let printer = &found.printers[0];
        assert_eq!(
            printer.addresses,
            vec![IpAddr::from(local(1)), IpAddr::from(local(2))]
        );
        assert_eq!(printer.warning.as_deref(), Some(TWO_ADDRESSES));
        assert!(!found.truncated);
        assert_eq!(printer.name.as_deref(), Some("Real"));
    }

    #[test]
    fn an_address_past_the_address_limit_is_left_out_and_says_so() {
        let (socket, at) = loopback();
        for last in 1..=5u8 {
            announce(at, last, SERIAL, "Many");
        }
        let found = listen(&socket, &x2d(), short(WINDOW));
        let printer = &found.printers[0];
        assert_eq!(printer.addresses.len(), MAX_ADDRESSES);
        assert!(found.truncated);
        assert_eq!(printer.warning.as_deref(), Some(TWO_ADDRESSES));
    }

    #[test]
    fn one_address_that_announces_two_serials_is_warned_about() {
        let (socket, at) = loopback();
        announce(at, 1, SERIAL, "A");
        announce(at, 1, "20P0AB987654321", "B");
        let found = listen(&socket, &x2d(), short(WINDOW));
        assert_eq!(found.printers.len(), 2, "{found:?}");
        for printer in &found.printers {
            assert_eq!(printer.warning.as_deref(), Some(SHARED_ADDRESS));
        }
    }

    #[test]
    fn a_serial_past_the_printer_limit_still_marks_its_address_as_shared() {
        // Only one printer is kept; the second serial from the same address is left out, yet
        // the kept one is warned that its address announced another serial.
        let (socket, at) = loopback();
        announce(at, 1, SERIAL, "A");
        announce(at, 1, "20P0AB987654321", "B");
        let found = listen(
            &socket,
            &x2d(),
            DiscoverLimits {
                printers: 1,
                ..short(WINDOW)
            },
        );
        assert_eq!(found.printers.len(), 1, "{found:?}");
        assert!(found.truncated);
        assert_eq!(found.printers[0].warning.as_deref(), Some(SHARED_ADDRESS));
    }

    #[test]
    fn two_printers_are_both_offered() {
        let (socket, at) = loopback();
        announce(at, 1, SERIAL, "A");
        announce(at, 3, "20P0AB987654321", "B");
        let found = listen(&socket, &x2d(), short(WINDOW));
        assert_eq!(found.printers.len(), 2, "{found:?}");
        assert!(
            found
                .printers
                .iter()
                .all(|printer| printer.warning.is_none())
        );
    }

    #[test]
    fn junk_does_not_end_the_window_and_a_spoof_with_junk_is_warned_about() {
        // A spoof that claims the real serial, then more than the parse limit of junk sent at
        // a steady pace while the look runs, then the real printer: the junk is dropped
        // unparsed, the window lasts, nothing is cut short, and both addresses show.
        let (socket, at) = loopback();
        announce(at, 2, SERIAL, "Spoof");
        let stop = Arc::new(AtomicBool::new(false));
        let junk = junk_while(at, Duration::from_micros(500), Arc::clone(&stop));
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(WINDOW));
            announce(at, 1, SERIAL, "Real");
        });
        let started = Instant::now();
        let found = listen(&socket, &x2d(), short(2 * WINDOW));
        stop.store(true, Ordering::Relaxed);
        late.join().unwrap();
        junk.join().unwrap();
        assert!(started.elapsed() >= Duration::from_millis(2 * WINDOW));
        assert!(found.received > MAX_DATAGRAMS, "{}", found.received);
        assert!(
            !found.truncated,
            "junk is not parsed, so it cannot cut the look short"
        );
        assert!(found.noisy, "that much junk makes the look noisy");
        assert_eq!(found.printers.len(), 1, "{found:?}");
        let printer = &found.printers[0];
        assert_eq!(
            printer.addresses,
            vec![IpAddr::from(local(2)), IpAddr::from(local(1))]
        );
        assert_eq!(printer.warning.as_deref(), Some(TWO_ADDRESSES));
    }

    #[test]
    fn announcements_past_the_parse_limit_cut_the_look_short() {
        let (socket, at) = loopback();
        let one = notify("127.0.0.1", SERIAL, "Only").into_bytes();
        send_from(local(1), at, &vec![one; 8]);
        let found = listen(
            &socket,
            &x2d(),
            DiscoverLimits {
                datagrams: 3,
                ..short(WINDOW)
            },
        );
        assert_eq!(found.printers.len(), 1, "{found:?}");
        assert!(found.truncated);
        assert_eq!((found.received, found.dropped), (8, 5));
    }

    #[test]
    fn a_flood_is_cut_at_the_printer_limit() {
        let (socket, at) = loopback();
        let distinct: Vec<Vec<u8>> = (0..40)
            .map(|i| notify("127.0.0.1", &format!("20P0AB{i:09}"), "Flood").into_bytes())
            .collect();
        send_from(local(1), at, &distinct);
        let found = listen(
            &socket,
            &x2d(),
            DiscoverLimits {
                datagrams: 1000,
                printers: 1000,
                ..short(WINDOW)
            },
        );
        assert_eq!(found.printers.len(), MAX_PRINTERS, "{found:?}");
        assert!(found.truncated);
    }

    #[test]
    fn the_deadline_holds_while_datagrams_keep_arriving() {
        // A trickle (each wake-up must wait only for the time that is left) and a flood
        // (the drain loop must check the deadline too).
        for every in [Duration::from_millis(5), Duration::ZERO] {
            let (socket, at) = loopback();
            let stop = Arc::new(AtomicBool::new(false));
            let junk = junk_while(at, every, Arc::clone(&stop));
            let started = Instant::now();
            let found = listen(&socket, &x2d(), short(WINDOW));
            let took = started.elapsed();
            stop.store(true, Ordering::Relaxed);
            junk.join().unwrap();
            assert!(found.received > 10, "{found:?}");
            assert!(
                took >= Duration::from_millis(WINDOW)
                    && took < Duration::from_millis(WINDOW + SLACK),
                "{every:?}: {took:?}"
            );
        }
    }

    #[test]
    fn a_wake_up_late_in_the_window_waits_only_for_the_time_that_is_left() {
        // One datagram at three quarters of the window, then silence: the look still ends at
        // its deadline, not a whole window after the wake-up.
        let (socket, at) = loopback();
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(WINDOW * 3 / 4));
            send_from(local(1), at, &[b"x".to_vec()]);
        });
        let started = Instant::now();
        let found = listen(&socket, &x2d(), short(WINDOW));
        let took = started.elapsed();
        late.join().unwrap();
        assert_eq!(found.received, 1);
        assert!(
            took < Duration::from_millis(WINDOW + WINDOW / 2),
            "{took:?}: waited a whole window again"
        );
    }

    #[test]
    fn a_flood_from_many_senders_does_not_hold_the_drain_past_the_deadline() {
        // Four senders without pause: the drain loop may never see an empty queue, so it
        // must check the deadline itself.
        let (socket, at) = loopback();
        let stop = Arc::new(AtomicBool::new(false));
        let senders: Vec<_> = (0..4)
            .map(|_| junk_while(at, Duration::ZERO, Arc::clone(&stop)))
            .collect();
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        let found = listen(&socket, &x2d(), short(WINDOW));
        let took = started.elapsed();
        stop.store(true, Ordering::Relaxed);
        for sender in senders {
            sender.join().unwrap();
        }
        assert!(found.received > 100, "{found:?}");
        assert!(found.noisy);
        assert!(took < Duration::from_millis(WINDOW + SLACK), "{took:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_or_unreadable_drop_count_is_unknown_not_quiet() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops\n\
             1: 0100007F:07E5 00000000:0000 07 00000000:00000000 00:00000000 00000000  1000        0 4242 2 0000000000000000 7\n";
        let read = Some(table.to_owned());
        assert_eq!(drops_in_tables(&[read.clone(), None], "4242"), Some(7));
        assert_eq!(drops_in_tables(&[None, read.clone()], "4242"), Some(7));
        // The socket not in the table, no table, an empty or garbled one: no count.
        assert_eq!(drops_in_tables(&[read.clone(), None], "4243"), None);
        assert_eq!(drops_in_tables(&[None, None], "4242"), None);
        assert_eq!(drops_in_tables(&[Some(String::new())], "4242"), None);
        assert_eq!(
            drops_in_tables(&[Some(table.replace(" 7\n", " x\n"))], "4242"),
            None
        );
        assert_eq!(dropped_between(Some(7), Some(7)), Some(false));
        assert_eq!(dropped_between(Some(7), Some(9)), Some(true));
        for (before, after) in [
            (None, Some(7)),
            (Some(7), None),
            (None, None),
            (Some(9), Some(7)),
        ] {
            assert_eq!(dropped_between(before, after), None, "{before:?} {after:?}");
        }
    }

    /// A socket that keeps failing ends the look before its deadline, and the look says so.
    /// The descriptor of a loopback socket is replaced by one of `/dev/null`: it can be made
    /// non-blocking and polls as readable, but every receive fails (not a socket).
    #[cfg(unix)]
    #[test]
    fn a_look_whose_socket_keeps_failing_ends_early_and_says_so() {
        use std::os::fd::AsRawFd;

        let (socket, _) = loopback();
        let null = std::fs::File::open("/dev/null").unwrap();
        // SAFETY: both descriptors are open; `dup2` makes the socket's number refer to
        // `/dev/null`, which the socket then owns and closes.
        assert!(unsafe { libc::dup2(null.as_raw_fd(), socket.as_raw_fd()) } >= 0);
        let started = Instant::now();
        let found = listen(&socket, &x2d(), short(WINDOW));
        assert!(found.ended_early, "{found:?}");
        assert!(
            started.elapsed() < Duration::from_millis(WINDOW),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(found.received, MAX_ERRORS_IN_A_ROW as usize);
        assert!(found.printers.is_empty());
        // A look that runs to its deadline did not end early.
        let (quiet, _) = loopback();
        assert!(!listen(&quiet, &x2d(), short(50)).ended_early);
    }

    #[test]
    fn a_signal_during_the_wait_does_not_end_the_look() {
        extern "C" fn ignore(_: libc::c_int) {}
        // SAFETY: installs a handler that does nothing for SIGUSR2, which nothing else in the
        // test binary uses; `sa_flags` without SA_RESTART so that poll returns EINTR.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = ignore as extern "C" fn(libc::c_int) as usize;
            libc::sigaction(libc::SIGUSR2, &action, std::ptr::null_mut());
        }
        let (socket, at) = loopback();
        let me = unsafe { libc::pthread_self() };
        let poker = std::thread::spawn(move || {
            for _ in 0..5 {
                std::thread::sleep(Duration::from_millis(WINDOW / 8));
                // SAFETY: the listening thread is alive until the look ends after these.
                unsafe { libc::pthread_kill(me, libc::SIGUSR2) };
            }
        });
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(WINDOW * 3 / 4));
            announce(at, 1, SERIAL, "Late");
        });
        let started = Instant::now();
        let found = listen(&socket, &x2d(), short(WINDOW));
        poker.join().unwrap();
        late.join().unwrap();
        assert!(started.elapsed() >= Duration::from_millis(WINDOW));
        assert_eq!(found.printers.len(), 1, "{found:?}");
    }

    #[test]
    fn two_listeners_can_share_the_port() {
        let (first, at) = loopback();
        let second = open_listener(at).unwrap();
        assert_eq!(second.local_addr().unwrap(), first.local_addr().unwrap());
        let plain = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        assert!(open_listener(plain.local_addr().unwrap()).is_err());
    }

    #[test]
    fn the_window_is_bounded_and_untrusted_text_is_cut_and_cleaned() {
        assert_eq!(
            DiscoverLimits {
                window: Duration::from_secs(3600),
                datagrams: usize::MAX,
                printers: usize::MAX,
                allow_loopback: false,
            }
            .bounded(),
            DiscoverLimits {
                window: MAX_WINDOW,
                datagrams: MAX_DATAGRAMS,
                printers: MAX_PRINTERS,
                allow_loopback: false,
            }
        );
        let (socket, at) = loopback();
        let started = Instant::now();
        let found = listen(&socket, &x2d(), short(WINDOW));
        assert!(found.printers.is_empty() && found.received == 0);
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(WINDOW) && took < Duration::from_millis(WINDOW + SLACK)
        );
        // Every text field is cleaned and cut, the name to 64 and the others to 16.
        let long = "N".repeat(500);
        let text = notify("127.0.0.1", SERIAL, &format!("A\u{7}{long}"))
            .replace(
                "DevModel.bambu.com: N6",
                &format!("DevModel.bambu.com: M\u{202E}{long}"),
            )
            .replace(
                "DevConnect.bambu.com: lan",
                &format!("DevConnect.bambu.com: l\u{200B}{long}"),
            )
            .replace(
                "DevBind.bambu.com: free",
                &format!("DevBind.bambu.com: f\u{2066}{long}"),
            );
        send_from(local(1), at, &[text.into_bytes()]);
        let found = listen(&socket, &x2d(), short(WINDOW));
        let printer = &found.printers[0];
        let name = printer.name.clone().unwrap();
        assert_eq!(name.chars().count(), MAX_NAME_CHARS);
        assert!(!name.contains('\u{7}'));
        for (field, first) in [
            (&printer.model_code, 'M'),
            (&printer.connect_mode, 'l'),
            (&printer.bind_state, 'f'),
        ] {
            let text = field.clone().unwrap();
            assert_eq!(text.chars().count(), MAX_MODEL_CHARS, "{text}");
            assert!(
                text.starts_with(first) && text[1..].chars().all(|c| c == 'N'),
                "{text:?}"
            );
        }
        // Format characters go too, as text and in JSON; before the cut, so a run of them
        // cannot push the text out, and a value of nothing else is absent.
        let tricky = "ab\u{202E}cd\u{2066}e\u{200B}f\u{2028}g\u{FEFF}h\u{AD}i\u{E0041}j\u{890}k\u{891}l\u{7}m";
        assert_eq!(clean_untrusted_text(tricky), "abcdefghijklm");
        announce(at, 1, SERIAL, tricky);
        let found = listen(&socket, &x2d(), short(WINDOW));
        assert_eq!(found.printers[0].name.as_deref(), Some("abcdefghijklm"));
        assert!(
            serde_json::to_string(&found)
                .unwrap()
                .contains("\"abcdefghijklm\"")
        );
        let hidden_then_text = format!("{}Shop", "\u{200B}".repeat(128));
        announce(at, 1, SERIAL, &hidden_then_text);
        let found = listen(&socket, &x2d(), short(WINDOW));
        assert_eq!(found.printers[0].name.as_deref(), Some("Shop"));
        announce(at, 1, SERIAL, &"\u{200B}".repeat(10));
        let found = listen(&socket, &x2d(), short(WINDOW));
        assert_eq!(found.printers[0].name, None);
    }
}
