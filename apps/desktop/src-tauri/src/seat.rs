//! Waits, before the window is made, until there is a display and it has a mouse or a
//! keyboard, and notices when an open window has lost them.
//!
//! GTK takes the display's seat (its mouse and keyboard) only while it opens the display.
//! On a Wayland display that gets its seat later, the window is drawn but no click or key
//! ever reaches it, and neither showing it again nor opening another window in the same
//! process helps. WSL's display is such a one: when the window is what starts WSL, the
//! program can be there before Windows has connected the mouse and the keyboard, or before
//! the display itself. Without any display GTK does not start at all.
//!
//! For the same reason a window goes dead when the display takes its seat away while the
//! window is open, also when it offers a new one right after.
//!
//! Guarantees:
//!
//! - [`wait`] runs before GTK opens the display, and ends after [`LONGEST`] at the latest,
//!   whatever it waited for.
//! - It waits for a display only while neither the Wayland nor the X11 socket GTK could use
//!   is there. With the X11 one alone it does not wait: GTK falls back to it, and X11 has a
//!   mouse and a keyboard at all times.
//! - It asks a Wayland display for its seat over a connection of its own, which it closes
//!   again. It sends two requests, the list of what the display offers and a note for its
//!   end, and changes nothing there. It waits until the display offers a seat.
//! - A display it cannot ask (another toolkit backend chosen, an answer it does not
//!   understand) is no reason to wait: the window opens as without it.
//! - [`watch`] tells once that every seat the display had when the window opened is gone. It
//!   heals and restarts nothing. It sleeps until the display says something, does not keep
//!   the program alive, and ends without a word when it cannot do its work.

use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

/// How long a window waits, for the display and for its mouse and keyboard together.
pub const LONGEST: Duration = Duration::from_secs(15);
/// How often it looks whether there is a display.
const LOOK_EVERY: Duration = Duration::from_millis(50);
/// Where X11 displays have their sockets.
const X11_SOCKETS: &str = "/tmp/.X11-unix";

/// What [`wait`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub display: Display,
    pub seat: Seat,
}

impl Found {
    /// The lines for the log: one for each thing that was waited for.
    #[must_use]
    pub fn log_lines(self) -> Vec<String> {
        [self.display.log_line(), self.seat.log_line()]
            .into_iter()
            .flatten()
            .collect()
    }
}

/// Whether there is a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    /// It was there already, or the environment names none that could be waited for.
    NoWait,
    /// It came after this time.
    Came(Duration),
    /// None came in this time.
    Missing(Duration),
}

impl Display {
    fn log_line(self) -> Option<String> {
        match self {
            Self::NoWait => None,
            Self::Came(after) => Some(format!(
                "hotend-desktop: there was no display yet; it came after {} ms",
                after.as_millis()
            )),
            Self::Missing(after) => Some(format!(
                "hotend-desktop: there is still no display after {} s; the window cannot open \
                 without one",
                after.as_secs_f64().round()
            )),
        }
    }
}

/// Whether the display has a mouse or a keyboard.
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
    fn log_line(self) -> Option<String> {
        match self {
            Self::NoWait => None,
            Self::Came(after) => Some(format!(
                "hotend-desktop: the display had no mouse or keyboard yet; they came after {} ms",
                after.as_millis()
            )),
            Self::Missing(after) => Some(format!(
                "hotend-desktop: the display still has no mouse or keyboard after {} s; the \
                 window opens all the same and may not react to clicks and keys",
                after.as_secs_f64().round()
            )),
        }
    }
}

/// Waits for the display GTK is about to open, and for its seat.
#[must_use]
pub fn wait() -> Found {
    let env = |name: &str| std::env::var_os(name);
    wait_for(
        wayland_socket(env).as_deref(),
        x11_display(env, Path::new(X11_SOCKETS)).as_ref(),
        LONGEST,
    )
}

fn wait_for(wayland: Option<&Path>, x11: Option<&X11>, longest: Duration) -> Found {
    let start = Instant::now();
    let mut looked = false;
    loop {
        let came = || {
            if looked {
                Display::Came(start.elapsed())
            } else {
                Display::NoWait
            }
        };
        if let Some(connection) = wayland.and_then(|socket| UnixStream::connect(socket).ok()) {
            let display = came();
            return Found {
                display,
                seat: ask_for_seat(connection, longest.saturating_sub(start.elapsed())),
            };
        }
        if (wayland.is_none() && x11.is_none()) || x11.is_some_and(X11::is_there) {
            return Found {
                display: came(),
                seat: Seat::NoWait,
            };
        }
        let left = longest.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Found {
                display: Display::Missing(longest),
                seat: Seat::NoWait,
            };
        }
        looked = true;
        thread::sleep(left.min(LOOK_EVERY));
    }
}

/// The X11 display `DISPLAY` names.
#[derive(Debug, PartialEq, Eq)]
enum X11 {
    /// On this computer, at this socket.
    Socket(PathBuf),
    /// On another computer: nothing to look for here.
    Elsewhere,
}

impl X11 {
    /// Looks only, and does not connect: where the X11 server starts with its first program,
    /// as on WSL, a connection would start it.
    fn is_there(&self) -> bool {
        match self {
            Self::Elsewhere => true,
            Self::Socket(socket) => {
                socket.exists()
                    // A server may listen without a file; the system's list then names it.
                    || std::fs::read_to_string("/proc/net/unix").is_ok_and(|list| {
                        let name = format!("@{}", socket.display());
                        list.lines().any(|line| line.ends_with(&name))
                    })
            }
        }
    }
}

/// The X11 display GTK would use, if it may use one: `[host]:number[.screen]`.
fn x11_display(env: impl Fn(&str) -> Option<OsString>, sockets: &Path) -> Option<X11> {
    if let Some(backends) = env("GDK_BACKEND").filter(|value| !value.is_empty()) {
        let backends = backends.to_string_lossy().into_owned();
        if !backends.split(',').any(|name| name == "x11" || name == "*") {
            return None;
        }
    }
    let display = env("DISPLAY")?.into_string().ok()?;
    let (host, number) = display.rsplit_once(':')?;
    if !host.is_empty() && host != "unix" {
        return Some(X11::Elsewhere);
    }
    let number = number.split('.').next().unwrap_or_default();
    (!number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| X11::Socket(sockets.join(format!("X{number}"))))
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

/// Calls `lost` once, from a thread of its own, when every seat the display has now is gone.
/// Call it when the window has been made: those are the seats GTK took.
pub fn watch(lost: impl FnOnce() + Send + 'static) {
    let Some(socket) = wayland_socket(|name| std::env::var_os(name)) else {
        return;
    };
    // Without the thread the window is as good as without this function.
    let _ = thread::Builder::new()
        .name("hotend-seat".to_owned())
        .spawn(move || {
            if UnixStream::connect(socket).is_ok_and(seats_go) {
                lost();
            }
        });
}

/// Returns when the seats the display has now are gone (true), or when there is none, or
/// the display ends or cannot be understood (false).
fn seats_go(mut display: UnixStream) -> bool {
    if ask_what_is_offered(&mut display).is_err() {
        return false;
    }
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    let mut seats = Vec::new();
    let mut listed = false;
    loop {
        loop {
            match next_event(&mut bytes) {
                Event::Seat(name) if !listed => seats.push(name),
                Event::Withdrawn(name) => seats.retain(|seat| *seat != name),
                Event::Listed if seats.is_empty() => return false,
                Event::Listed => listed = true,
                Event::Seat(_) | Event::Other => {}
                Event::Incomplete => break,
                Event::Unknown => return false,
            }
            if listed && seats.is_empty() {
                return true;
            }
        }
        match display.read(&mut chunk) {
            Ok(0) => return false,
            Ok(count) => bytes.extend_from_slice(chunk.get(..count).unwrap_or_default()),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return false,
        }
    }
}

/// Asks for the list of what the display offers, now and from now on, and for a note where
/// the list of now ends.
fn ask_what_is_offered(display: &mut UnixStream) -> std::io::Result<()> {
    let mut requests = Vec::new();
    // wl_display.get_registry(new id 2), then wl_display.sync(new id 3). A message is the
    // object's id, its size and number in one word, and its arguments, in native words.
    for word in [DISPLAY, 12 << 16 | 1, REGISTRY, DISPLAY, 12 << 16, LISTED] {
        requests.extend_from_slice(&word.to_ne_bytes());
    }
    display.write_all(&requests)
}

fn ask_for_seat(mut display: UnixStream, longest: Duration) -> Seat {
    let start = Instant::now();
    if ask_what_is_offered(&mut display).is_err() {
        return Seat::NoWait;
    }
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    // Whether the display has told all it offered at the moment it was asked.
    let mut listed = false;
    loop {
        loop {
            match next_event(&mut bytes) {
                Event::Seat(_) if listed => return Seat::Came(start.elapsed()),
                Event::Seat(_) | Event::Unknown => return Seat::NoWait,
                Event::Listed => listed = true,
                Event::Withdrawn(_) | Event::Other => {}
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
    /// The display offers a seat, under this name.
    Seat(u32),
    /// The display no longer offers what had this name.
    Withdrawn(u32),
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
    let (Some(object), Some(head)) = (word(bytes, 0), word(bytes, 4)) else {
        return Event::Incomplete;
    };
    let (size, number) = ((head >> 16) as usize, head & 0xffff);
    if size < 8 || size % 4 != 0 {
        return Event::Unknown;
    }
    // Only this message is read, whatever follows it.
    let Some(message) = bytes.get(..size) else {
        return Event::Incomplete;
    };
    let event = match (object, number) {
        (REGISTRY, 0) => offered(message).unwrap_or(Event::Unknown),
        // wl_registry.global_remove(name)
        (REGISTRY, 1) if size == 12 => word(message, 8).map_or(Event::Unknown, Event::Withdrawn),
        (REGISTRY, _) => Event::Unknown,
        (LISTED, 0) => Event::Listed,
        (DISPLAY, 0) => Event::Unknown,
        _ => Event::Other,
    };
    bytes.drain(..size);
    event
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_ne_bytes(four.try_into().ok()?))
}

/// wl_registry.global(name, interface, version): the interface is its length with the closing
/// zero byte, then the text, filled up to whole words. None when the message is not as long
/// as that says.
fn offered(message: &[u8]) -> Option<Event> {
    let (name, length) = (word(message, 8)?, word(message, 12)? as usize);
    let version = length.checked_next_multiple_of(4)?.checked_add(16)?;
    if version.checked_add(4)? != message.len() {
        return None;
    }
    Some(if message.get(16..16 + length)? == b"wl_seat\0" {
        Event::Seat(name)
    } else {
        Event::Other
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};
    use std::thread::JoinHandle;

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

    fn wait_at(socket: &Path, longest: Duration) -> Seat {
        let found = wait_for(Some(socket), None, longest);
        assert_eq!(found.display, Display::NoWait);
        found.seat
    }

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
        let Seat::Missing(after) = wait_at(&socket, longest) else {
            panic!("no seat came");
        };
        // What was left of the bound once the display was found.
        assert!(after <= longest && after > longest / 2, "{after:?}");
        assert!(start.elapsed() >= longest);
        assert!(
            Seat::Missing(LONGEST - Duration::from_millis(1))
                .log_line()
                .unwrap()
                .contains("after 15 s")
        );
        server.join().unwrap();
    }

    fn withdrawn(name: u32) -> Vec<u8> {
        message(REGISTRY, 1, &name.to_ne_bytes())
    }

    fn lost(parts: Vec<(u64, Vec<u8>)>, keep: bool) -> bool {
        let (_folder, socket, server) = display(parts, keep);
        let lost = seats_go(UnixStream::connect(&socket).unwrap());
        server.join().unwrap();
        lost
    }

    #[test]
    fn the_loss_of_every_seat_the_window_had_is_noticed() {
        let first = || [global(1, "wl_shm"), global(2, "wl_seat"), listed()].concat();
        assert!(lost(vec![(0, first()), (50, withdrawn(2))], true));
        // A new seat does not help the window, whether it comes before the old one goes or
        // after it.
        let replaced = [global(3, "wl_seat"), withdrawn(2)].concat();
        assert!(lost(vec![(0, first()), (50, replaced)], true));
        let two = [global(2, "wl_seat"), global(4, "wl_seat"), listed()].concat();
        let both = vec![(0, two.clone()), (20, withdrawn(4)), (20, withdrawn(2))];
        assert!(lost(both, true));

        // One of two, something else, or a seat that came later: the window still reacts.
        // The display then ends, and with it the watch.
        assert!(!lost(vec![(0, two), (20, withdrawn(4))], false));
        assert!(!lost(vec![(0, first()), (20, withdrawn(1))], false));
        let later = [global(3, "wl_seat"), withdrawn(3)].concat();
        assert!(!lost(vec![(0, first()), (20, later)], false));
    }

    #[test]
    fn a_watch_that_cannot_work_ends_without_a_word() {
        // No seat from the start, an error, another protocol.
        let none = [
            global(1, "wl_shm"),
            listed(),
            global(2, "wl_seat"),
            withdrawn(2),
        ]
        .concat();
        assert!(!lost(vec![(0, none)], true));
        assert!(!lost(vec![(0, message(DISPLAY, 0, &[0; 12]))], true));
        assert!(!lost(
            vec![(0, b"HTTP/1.1 400 Bad Request\r\n\r\n".to_vec())],
            true
        ));
    }

    #[test]
    fn a_message_is_never_completed_from_the_one_after_it() {
        // Each is too short or too long for what it says, and the bytes of the next message
        // would fill it up.
        let seat = global(2, "wl_seat");
        let cut = |size: usize| message(REGISTRY, 0, &seat[8..size]);
        for malformed in [
            message(REGISTRY, 1, &[]),
            message(REGISTRY, 1, &[0; 8]),
            cut(8),
            cut(12),
            cut(16),
            cut(20),
            cut(24),
            message(REGISTRY, 0, &[&seat[8..], &[0; 4]].concat()),
            // A text longer than any message.
            message(REGISTRY, 0, &[[0; 4], [0xff; 4], [0; 4]].concat()),
        ] {
            let mut bytes = [malformed.clone(), seat.clone()].concat();
            assert!(
                matches!(next_event(&mut bytes), Event::Unknown),
                "{malformed:?}"
            );
        }
        let mut bytes = [withdrawn(7), seat].concat();
        assert!(matches!(next_event(&mut bytes), Event::Withdrawn(7)));
        assert!(matches!(next_event(&mut bytes), Event::Seat(2)));
        assert!(matches!(next_event(&mut bytes), Event::Incomplete) && bytes.is_empty());
    }

    #[test]
    fn a_display_that_cannot_be_asked_is_not_waited_for() {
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
    fn a_display_that_comes_later_is_waited_for_and_then_asked() {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("wayland-0");
        let x11 = X11::Socket(folder.path().join("X0"));
        let (there, seat_after) = (socket.clone(), Duration::from_millis(100));
        let server = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            let (mut client, _) = UnixListener::bind(there).unwrap().accept().unwrap();
            client.write_all(&listed()).unwrap();
            thread::sleep(seat_after);
            client.write_all(&global(1, "wl_seat")).unwrap();
            let _ = client.read(&mut [0; 64]);
        });
        let found = wait_for(Some(&socket), Some(&x11), LONG);
        let (Display::Came(display), Seat::Came(seat)) = (found.display, found.seat) else {
            panic!("both came: {found:?}");
        };
        assert!(
            display >= Duration::from_millis(200) && seat >= seat_after,
            "{found:?}"
        );
        let lines = found.log_lines();
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].contains("no display yet; it came after"),
            "{lines:?}"
        );
        server.join().unwrap();
    }

    #[test]
    fn one_bound_holds_for_the_display_and_its_seat_together() {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("wayland-0");
        let there = socket.clone();
        let server = thread::spawn(move || {
            thread::sleep(Duration::from_millis(400));
            let (mut client, _) = UnixListener::bind(there).unwrap().accept().unwrap();
            client.write_all(&listed()).unwrap();
            while client.read(&mut [0; 64]).is_ok_and(|count| count > 0) {}
        });
        let longest = Duration::from_millis(1000);
        let Found {
            display: Display::Came(_),
            seat: Seat::Missing(seat),
        } = wait_for(Some(&socket), None, longest)
        else {
            panic!("the display came, the seat did not");
        };
        assert!(seat <= Duration::from_millis(600), "{seat:?}");
        server.join().unwrap();
    }

    #[test]
    fn an_x11_display_alone_is_not_waited_for() {
        let folder = tempfile::tempdir().unwrap();
        let (wayland, x0) = (folder.path().join("wayland-0"), folder.path().join("X0"));
        let no_wait = Found {
            display: Display::NoWait,
            seat: Seat::NoWait,
        };
        std::fs::write(&x0, "").unwrap();
        let there = X11::Socket(x0);
        assert_eq!(wait_for(Some(&wayland), Some(&there), LONG), no_wait);
        assert_eq!(
            wait_for(Some(&wayland), Some(&X11::Elsewhere), LONG),
            no_wait
        );
        // The environment names no display: none can come.
        assert_eq!(wait_for(None, None, LONG), no_wait);
        assert!(no_wait.log_lines().is_empty());
        // One without a file, which the system's list names.
        let name = folder.path().join("X7");
        let address = SocketAddr::from_abstract_name(name.to_str().unwrap()).unwrap();
        let hidden = X11::Socket(name);
        assert!(!hidden.is_there());
        let _server = UnixListener::bind_addr(&address).unwrap();
        assert!(hidden.is_there());
    }

    #[test]
    fn no_display_at_all_is_given_up_in_time() {
        let folder = tempfile::tempdir().unwrap();
        let (wayland, x11) = (
            folder.path().join("w"),
            X11::Socket(folder.path().join("X0")),
        );
        let longest = Duration::from_millis(300);
        let start = Instant::now();
        let found = wait_for(Some(&wayland), Some(&x11), longest);
        assert!(start.elapsed() >= longest);
        assert_eq!(found.display, Display::Missing(longest));
        assert_eq!(found.log_lines().len(), 1);
        // A socket nobody listens at is no display either.
        drop(UnixListener::bind(&wayland).unwrap());
        assert!(wayland.exists());
        let found = wait_for(Some(&wayland), Some(&x11), longest);
        assert_eq!(found.display, Display::Missing(longest));
    }

    #[test]
    fn the_x11_display_is_the_one_gtk_opens() {
        let x11 = |set: &[(&str, &str)]| {
            x11_display(
                |name| {
                    set.iter()
                        .find(|(key, _)| *key == name)
                        .map(|(_, value)| OsString::from(value))
                },
                Path::new("/x"),
            )
        };
        let socket = |name: &str| Some(X11::Socket(Path::new("/x").join(name)));
        assert_eq!(x11(&[("DISPLAY", ":0")]), socket("X0"));
        assert_eq!(
            x11(&[("DISPLAY", "unix:12.1"), ("GDK_BACKEND", "")]),
            socket("X12")
        );
        assert_eq!(
            x11(&[("DISPLAY", ":1"), ("GDK_BACKEND", "wayland,x11")]),
            socket("X1")
        );
        assert_eq!(x11(&[("DISPLAY", "far:10.0")]), Some(X11::Elsewhere));
        assert_eq!(x11(&[("DISPLAY", ":1"), ("GDK_BACKEND", "wayland")]), None);
        for nothing in ["", ":", ":x", "0"] {
            assert_eq!(x11(&[("DISPLAY", nothing)]), None, "{nothing:?}");
        }
        assert_eq!(x11(&[]), None);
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
