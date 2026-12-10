//! Waits, before the window is made, until the display has a mouse or a keyboard.
//!
//! GTK takes the display's seat (its mouse and keyboard) only while it opens the display.
//! On a Wayland display that gets its seat later, the window is drawn but no click or key
//! ever reaches it, and neither showing it again nor opening another window in the same
//! process helps. WSL's display is such a one: when the window is what starts WSL, the
//! program can be there before Windows has connected the mouse and the keyboard.
//!
//! Guarantees:
//!
//! - [`wait`] runs before GTK opens the display, and asks the display over a connection of
//!   its own, which it closes again. It sends two requests, the list of what the display
//!   offers and a note for its end, and changes nothing there.
//! - It ends when the display offers a seat, and after [`LONGEST`] at the latest.
//! - A display it cannot ask (no Wayland, another toolkit backend chosen, no socket, an
//!   answer it does not understand) is no reason to wait: the window opens as without it.

use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a window waits for the display's mouse and keyboard.
pub const LONGEST: Duration = Duration::from_secs(15);

/// What [`wait`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seat {
    /// The display had its seat already, or there is none to ask for.
    NoWait,
    /// The seat came after this time.
    Came(Duration),
    /// No seat came in this time.
    Missing(Duration),
}

impl Seat {
    /// The line for the log, when there was a wait.
    #[must_use]
    pub fn log_line(self) -> Option<String> {
        match self {
            Self::NoWait => None,
            Self::Came(after) => Some(format!(
                "hotend-desktop: the display had no mouse or keyboard yet; they came after {} ms",
                after.as_millis()
            )),
            Self::Missing(after) => Some(format!(
                "hotend-desktop: the display still has no mouse or keyboard after {} s; the \
                 window opens all the same and may not react to clicks and keys",
                after.as_secs()
            )),
        }
    }
}

/// Waits for the seat of the display GTK is about to open.
#[must_use]
pub fn wait() -> Seat {
    let socket = wayland_socket(|name| std::env::var_os(name));
    socket.map_or(Seat::NoWait, |socket| wait_at(&socket, LONGEST))
}

/// The socket GTK will open, if that is a Wayland one: GTK takes Wayland first unless
/// `GDK_BACKEND` names another, and `wayland-0` unless `WAYLAND_DISPLAY` names another.
fn wayland_socket(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    // A connection that was handed over already open; it can be used only once.
    if set("WAYLAND_SOCKET").is_some() {
        return None;
    }
    if let Some(backend) = set("GDK_BACKEND") {
        let first = backend.to_string_lossy();
        let first = first.split(',').next().unwrap_or_default();
        if first != "wayland" && first != "*" {
            return None;
        }
    }
    let name = set("WAYLAND_DISPLAY").unwrap_or_else(|| OsStr::new("wayland-0").to_owned());
    if Path::new(&name).is_absolute() {
        return Some(PathBuf::from(name));
    }
    set("XDG_RUNTIME_DIR").map(|folder| Path::new(&folder).join(name))
}

fn wait_at(socket: &Path, longest: Duration) -> Seat {
    let start = Instant::now();
    let Ok(mut display) = UnixStream::connect(socket) else {
        return Seat::NoWait;
    };
    let mut requests = Vec::new();
    // wl_display.get_registry(new id 2), then wl_display.sync(new id 3). A message is the
    // object's id, its size and number in one word, and its arguments, in native words.
    for word in [DISPLAY, 12 << 16 | 1, REGISTRY, DISPLAY, 12 << 16, LISTED] {
        requests.extend_from_slice(&word.to_ne_bytes());
    }
    if display.write_all(&requests).is_err() {
        return Seat::NoWait;
    }
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    // Whether the display has told all it offered at the moment it was asked.
    let mut listed = false;
    loop {
        loop {
            match next_event(&mut bytes) {
                Event::Seat if listed => return Seat::Came(start.elapsed()),
                Event::Seat | Event::Unknown => return Seat::NoWait,
                Event::Listed => listed = true,
                Event::Other => {}
                Event::Incomplete => break,
            }
        }
        let left = longest.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Seat::Missing(longest);
        }
        if display.set_read_timeout(Some(left)).is_err() {
            return Seat::NoWait;
        }
        match display.read(&mut chunk) {
            Ok(0) => return Seat::NoWait,
            Ok(count) => bytes.extend_from_slice(chunk.get(..count).unwrap_or_default()),
            // The time is up (the check above ends the wait), or a signal came.
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(_) => return Seat::NoWait,
        }
    }
}

const DISPLAY: u32 = 1;
const REGISTRY: u32 = 2;
const LISTED: u32 = 3;

enum Event {
    /// The display offers a seat.
    Seat,
    /// All that was on offer when it was asked has been told.
    Listed,
    Other,
    /// The rest of the message is still to come.
    Incomplete,
    /// An error of the display, or not its protocol.
    Unknown,
}

/// Takes the first whole message out of `bytes`.
fn next_event(bytes: &mut Vec<u8>) -> Event {
    let word = |at: usize| -> Option<u32> {
        let four = bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_ne_bytes(four.try_into().ok()?))
    };
    let (Some(object), Some(head)) = (word(0), word(4)) else {
        return Event::Incomplete;
    };
    let (size, number) = ((head >> 16) as usize, head & 0xffff);
    if size < 8 || size % 4 != 0 {
        return Event::Unknown;
    }
    if bytes.len() < size {
        return Event::Incomplete;
    }
    let event = match (object, number) {
        // wl_registry.global(name, interface, version): the interface is its length with
        // the closing zero byte, then the text.
        (REGISTRY, 0) => {
            if word(12) == Some(8) && bytes.get(16..24) == Some(b"wl_seat\0".as_slice()) {
                Event::Seat
            } else {
                Event::Other
            }
        }
        (LISTED, 0) => Event::Listed,
        (DISPLAY, 0) => Event::Unknown,
        _ => Event::Other,
    };
    bytes.drain(..size);
    event
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::thread::{self, JoinHandle};

    fn message(object: u32, number: u32, arguments: &[u8]) -> Vec<u8> {
        let size = 8 + u32::try_from(arguments.len()).unwrap();
        let mut bytes = object.to_ne_bytes().to_vec();
        bytes.extend_from_slice(&(size << 16 | number).to_ne_bytes());
        bytes.extend_from_slice(arguments);
        bytes
    }

    fn global(name: u32, interface: &str) -> Vec<u8> {
        let mut text = interface.as_bytes().to_vec();
        text.push(0);
        let mut arguments = name.to_ne_bytes().to_vec();
        arguments.extend_from_slice(&u32::try_from(text.len()).unwrap().to_ne_bytes());
        text.resize(text.len().next_multiple_of(4), 0);
        arguments.extend_from_slice(&text);
        arguments.extend_from_slice(&7_u32.to_ne_bytes());
        message(REGISTRY, 0, &arguments)
    }

    fn listed() -> Vec<u8> {
        message(LISTED, 0, &[0; 4])
    }

    /// A display that reads the two requests, sends each part after its pause, and then
    /// keeps the connection until the other side closes it, or closes it itself.
    fn display(
        parts: Vec<(u64, Vec<u8>)>,
        keep: bool,
    ) -> (tempfile::TempDir, PathBuf, JoinHandle<()>) {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("wayland-0");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let mut asked = [0_u8; 24];
            client.read_exact(&mut asked).unwrap();
            let mut expected = message(DISPLAY, 1, &REGISTRY.to_ne_bytes());
            expected.extend(message(DISPLAY, 0, &LISTED.to_ne_bytes()));
            assert_eq!(asked.as_slice(), expected);
            for (pause, bytes) in parts {
                thread::sleep(Duration::from_millis(pause));
                // The other side may have closed: it does as soon as it knows enough.
                if client.write_all(&bytes).is_err() {
                    return;
                }
            }
            if keep {
                assert_eq!(
                    client.read(&mut asked).unwrap_or(0),
                    0,
                    "nothing more is asked"
                );
            }
        });
        (folder, socket, server)
    }

    const LONG: Duration = Duration::from_secs(30);

    #[test]
    fn a_display_with_its_seat_is_not_waited_for() {
        let all = [global(1, "wl_compositor"), global(2, "wl_seat"), listed()].concat();
        let (_folder, socket, server) = display(vec![(0, all)], true);
        assert_eq!(wait_at(&socket, LONG), Seat::NoWait);
        server.join().unwrap();
    }

    #[test]
    fn a_seat_that_comes_later_is_waited_for() {
        let first = [global(1, "wl_compositor"), listed()].concat();
        let seat = global(7, "wl_seat");
        // In two pieces, cut inside a word.
        let parts = vec![
            (0, first),
            (200, seat[..13].to_vec()),
            (50, seat[13..].to_vec()),
        ];
        let (_folder, socket, server) = display(parts, true);
        let Seat::Came(after) = wait_at(&socket, LONG) else {
            panic!("the seat came");
        };
        assert!(
            after >= Duration::from_millis(250) && after < LONG,
            "{after:?}"
        );
        assert!(
            Seat::Came(after)
                .log_line()
                .unwrap()
                .contains("they came after")
        );
        server.join().unwrap();
    }

    #[test]
    fn a_display_without_a_seat_is_given_up_in_time() {
        let first = [
            global(1, "wl_compositor"),
            global(2, "wl_seat_manager"),
            listed(),
        ]
        .concat();
        let (_folder, socket, server) = display(vec![(0, first)], true);
        let longest = Duration::from_millis(300);
        let start = Instant::now();
        assert_eq!(wait_at(&socket, longest), Seat::Missing(longest));
        assert!(start.elapsed() >= longest);
        assert!(
            Seat::Missing(LONGEST)
                .log_line()
                .unwrap()
                .contains("after 15 s")
        );
        server.join().unwrap();
    }

    #[test]
    fn a_display_that_cannot_be_asked_is_not_waited_for() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(wait_at(&folder.path().join("none"), LONG), Seat::NoWait);
        // It closes the connection, answers with an error, or speaks something else.
        for answer in [
            listed(),
            message(DISPLAY, 0, &[0; 12]),
            b"HTTP/1.1 400 Bad Request\r\n\r\n".to_vec(),
        ] {
            let (_folder, socket, server) = display(vec![(0, answer)], false);
            assert_eq!(wait_at(&socket, LONG), Seat::NoWait);
            server.join().unwrap();
        }
    }

    #[test]
    fn the_socket_is_the_one_gtk_opens() {
        let socket = |set: &[(&str, &str)]| {
            wayland_socket(|name| {
                set.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            })
        };
        let run = ("XDG_RUNTIME_DIR", "/run/me");
        assert_eq!(socket(&[run]), Some("/run/me/wayland-0".into()));
        assert_eq!(
            socket(&[run, ("WAYLAND_DISPLAY", "w-1"), ("GDK_BACKEND", "")]),
            Some("/run/me/w-1".into())
        );
        assert_eq!(
            socket(&[("WAYLAND_DISPLAY", "/a/b"), ("GDK_BACKEND", "wayland,x11")]),
            Some("/a/b".into())
        );
        assert_eq!(
            socket(&[run, ("GDK_BACKEND", "*")]),
            Some("/run/me/wayland-0".into())
        );
        assert_eq!(socket(&[]), None);
        assert_eq!(socket(&[run, ("GDK_BACKEND", "x11")]), None);
        assert_eq!(socket(&[run, ("WAYLAND_SOCKET", "5")]), None);
        assert_eq!(Seat::NoWait.log_line(), None);
    }
}
