//! The moving picture through the watch view's connection: a stand-in camera on loopback (the
//! printer layer's `tests/support`) and a stand-in helper, a script run in the sandbox's
//! `decoder` profile as the real one is. With Cisco's library on this computer the real helper
//! does the same in an ignored test. Nothing here leaves the machine.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::net::Ipv4Addr;
use std::os::unix::fs::PermissionsExt;
use std::time::Instant;

use hotend_printer::ident::Serial;
use hotend_printer::lan::held::HeldLimits;

use super::*;
use crate::camera_watch::tests::live_camera::{self, LiveCamera, Plan};
use crate::camera_watch::tests::stand_in;
use crate::camera_watch::{Camera, Shown, Times, Watch, WatchError};
use crate::testutil::sandbox_usable;

/// The stand-in helper: reads a picture, then runs `BODY` for it. `give` answers a picture of
/// 2 by 1 pixels when one is wanted: how many pictures came, whether the first was a key
/// picture, and a name this helper drew when it started.
const SCRIPT: &str = r#"#!/usr/bin/python3 -I
import os, struct, sys, time
assert sys.argv[1] == "--stream"
open(sys.argv[2], "rb").read()
source, out = sys.stdin.buffer, sys.stdout.buffer
def say(answer):
    out.write(answer)
    out.flush()
def give(last=0):
    if flags & 2:
        say(b"\x02" + struct.pack("<II", 2, 1) + struct.pack("<HBB", count, began, last) + name)
    else:
        say(b"\x03")
count, began, keys = 0, 0, 0
name = os.urandom(2)
say(b"\x01")
while True:
    head = source.read(5)
    if not head:
        sys.exit(0)
    length, flags = struct.unpack("<IB", head)
    picture = source.read(length)
    assert len(picture) == length and picture[:4] == b"\0\0\0\1"
    count += 1
    keys += flags & 1
    if count == 1:
        began = flags & 1
    BODY
"#;

struct Setup {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    camera: LiveCamera,
    watch: Watch,
    turn: tokio::sync::Mutex<()>,
    tools: Tools,
}

fn times() -> Times {
    Times {
        held: HeldLimits {
            idle_for: Duration::from_millis(600),
            ..HeldLimits::default()
        },
        ..Times::default()
    }
}

/// A helper that does `body` for every picture, and the camera it decodes; none, with the
/// reason printed, where the sandbox may be missing.
fn setup(test: &str, body: &str) -> Option<Setup> {
    if !sandbox_usable(test) {
        return None;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let helper = root.join("hotend-decode");
    let body = body.trim().replace('\n', "\n    ");
    std::fs::write(&helper, SCRIPT.replace("BODY", &body)).unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let library = root.join("libmadeup.so");
    std::fs::write(&library, b"not a library").unwrap();
    let jobs = root.join("jobs");
    std::fs::create_dir(&jobs).unwrap();
    Some(Setup {
        camera: LiveCamera::start(Plan::default()),
        watch: Watch::default(),
        turn: tokio::sync::Mutex::default(),
        tools: Tools {
            library: Arc::new(move || Ok(library.clone())),
            helper,
            jobs,
            answer_for: ANSWER_FOR,
        },
        root,
        _tmp: tmp,
    })
}

fn who() -> (Ipv4Addr, Serial) {
    (Ipv4Addr::LOCALHOST, Serial::new(stand_in::SERIAL).unwrap())
}

impl Setup {
    async fn next(&self) -> Result<Shown, WatchError<()>> {
        self.watch
            .next(&self.turn, &who(), times(), Some(&self.tools), || {
                Ok(Camera {
                    who: who(),
                    target: self.camera.target(),
                    trust: self.camera.trust(),
                    code: self.camera.code(),
                })
            })
            .await
    }

    async fn frame(&self) -> Arc<Frame> {
        match self.next().await {
            Ok(Shown::Frame(frame)) => frame,
            Ok(Shown::Key(_)) => panic!("a key picture alone"),
            Err(error) => panic!("{error:?}"),
        }
    }

    async fn decoder_error(&self) -> DecodeError {
        match self.next().await {
            Err(WatchError::Decoder(error)) => error,
            Err(other) => panic!("{other:?}"),
            Ok(_) => panic!("a picture came"),
        }
    }

    /// The helper's processes: those that name this test's own folder.
    fn helpers(&self) -> usize {
        let root = self.root.to_str().unwrap();
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
            .filter(|line| String::from_utf8_lossy(line).contains(root))
            .count()
    }

    /// Whether every process of the helper and its folder are gone within `wait`.
    async fn helper_gone_within(&self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        loop {
            if self.helpers() == 0 && std::fs::read_dir(&self.tools.jobs).unwrap().count() == 0 {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// How many pictures the helper had read, whether the first was a key picture, the body's own
/// byte, and the helper's name.
fn told(frame: &Frame) -> (u16, bool, u8, u16) {
    assert_eq!((frame.width, frame.height, frame.rgb.len()), (2, 1, 6));
    let rgb = &frame.rgb;
    (
        u16::from_le_bytes([rgb[0], rgb[1]]),
        rgb[2] == 1,
        rgb[3],
        u16::from_le_bytes([rgb[4], rgb[5]]),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_helper_decodes_every_picture_of_one_connection_and_goes_with_it() {
    let Some(setup) = setup(
        "one_helper_decodes_every_picture_of_one_connection_and_goes_with_it",
        "give()",
    ) else {
        return;
    };
    let mut last = 0;
    let first = told(&*setup.frame().await);
    for _ in 0..30 {
        let frame = setup.frame().await;
        let (count, began_with_key, _, name) = told(&frame);
        assert!(began_with_key);
        assert_eq!(name, first.3, "the same helper");
        assert!(count > last, "{count} after {last}");
        last = count;
        assert!(frame.arrived.elapsed().unwrap_or_default() < Duration::from_secs(2));
        // As the window waits between two calls: the pictures meanwhile are decoded too.
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(last > 60, "{last} pictures decoded for 31 shown");
    assert_eq!(
        (setup.camera.connections(), setup.camera.most_open()),
        (1, 1)
    );
    // The view is closed: the connection goes, and the helper with it.
    assert!(setup.helper_gone_within(Duration::from_secs(3)).await);
    assert!(setup.camera.gone_within(Duration::from_millis(500)));
    // Opened again, it starts anew.
    assert!(told(&*setup.frame().await).1);
    assert_eq!(setup.camera.connections(), 2);
    // Dropped with a call just over, nothing stays behind.
    let Setup {
        watch, ref camera, ..
    } = setup;
    drop(watch);
    assert!(camera.gone_within(Duration::from_secs(2)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_in_takes_a_key_picture_while_the_view_goes_on_moving() {
    let Some(setup) = setup(
        "a_check_in_takes_a_key_picture_while_the_view_goes_on_moving",
        "give()",
    ) else {
        return;
    };
    let before = setup.frame().await.number;
    let _turn = setup.turn.lock().await;
    let who = who();
    let (check_in, frame) = tokio::join!(setup.watch.fresh(&who), setup.frame());
    assert!(check_in.unwrap().picture.number > 0);
    assert!(frame.number > before);
    assert!(setup.frame().await.number > frame.number);
    assert_eq!(
        (setup.camera.connections(), setup.camera.most_open()),
        (1, 1)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_helper_skips_pictures_and_never_falls_behind() {
    // The camera sends a picture about every 10 ms, this helper takes 60 ms for one.
    let Some(setup) = setup(
        "a_slow_helper_skips_pictures_and_never_falls_behind",
        "time.sleep(0.06)\ngive()",
    ) else {
        return;
    };
    for _ in 0..12 {
        let age = setup.frame().await.arrived.elapsed().unwrap_or_default();
        assert!(age < Duration::from_secs(2), "{age:?} old");
    }
    assert_eq!(setup.camera.connections(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_a_refusal_the_view_goes_on_at_the_next_key_picture() {
    // Every other stretch has a refused picture: never three in a row.
    let Some(setup) = setup(
        "after_a_refusal_the_view_goes_on_at_the_next_key_picture",
        "say(b'\\x05') if keys % 2 and not flags & 1 else give(keys & 0xFF)",
    ) else {
        return;
    };
    let mut last = 0;
    while last < 12 {
        last = told(&*setup.frame().await).2;
    }
    assert_eq!(setup.camera.connections(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_the_decoder_cannot_follow_is_shown_by_its_key_pictures() {
    let Some(setup) = setup(
        "a_stream_the_decoder_cannot_follow_is_shown_by_its_key_pictures",
        "say(b'\\x04' if flags & 1 else b'\\x05')",
    ) else {
        return;
    };
    let mut last = 0;
    for _ in 0..4 {
        match setup.next().await {
            Ok(Shown::Key(taken)) => {
                assert!(taken.picture.number > last);
                last = taken.picture.number;
            }
            Ok(Shown::Frame(_)) => panic!("a decoded picture"),
            Err(error) => panic!("{error:?}"),
        }
    }
    assert!(last > u64::from(BAD_GROUPS));
    // On the same connection, and without a helper that decodes for nobody.
    assert!(setup.helper_gone_within(Duration::from_secs(1)).await);
    assert!(setup.next().await.is_ok());
    assert_eq!(
        (setup.camera.connections(), setup.camera.most_open()),
        (1, 1)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_helper_that_dies_is_started_once_more_and_then_the_view_says_so() {
    let Some(setup) = setup(
        "a_helper_that_dies_is_started_once_more_and_then_the_view_says_so",
        "give()\nif count == 40:\n    sys.exit(1)",
    ) else {
        return;
    };
    let mut helpers = Vec::new();
    let error = loop {
        match setup.next().await {
            Ok(Shown::Frame(frame)) => {
                let (_, began_with_key, _, name) = told(&frame);
                assert!(began_with_key);
                if helpers.last() != Some(&name) {
                    helpers.push(name);
                }
            }
            Ok(Shown::Key(_)) => panic!("a key picture alone"),
            Err(WatchError::Decoder(error)) => break error,
            Err(other) => panic!("{other:?}"),
        }
    };
    assert_eq!(helpers.len(), 2, "one, and one more");
    assert_eq!(error, DecodeError::Failed);
    // "Try again" starts anew.
    setup.frame().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_helper_that_does_not_answer_in_time_is_ended() {
    let Some(mut setup) = setup(
        "a_helper_that_does_not_answer_in_time_is_ended",
        "time.sleep(60)",
    ) else {
        return;
    };
    setup.tools.answer_for = Duration::from_millis(300);
    assert_eq!(setup.decoder_error().await, DecodeError::Limits);
    assert!(setup.helper_gone_within(Duration::from_secs(3)).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_a_helper_may_not_give_ends_the_watching_at_once() {
    for (body, why) in [
        ("say(b'\\x09')", "its answer is none it may give"),
        // A picture nobody asked for, or none though one was wanted.
        (
            "say(b'\\x03' if flags & 2 else b'\\x02')",
            "its answer is none it may give",
        ),
        (
            "say(b'\\x02' + struct.pack('<II', 1025, 1)) if flags & 2 else give()",
            "the picture's size is out of range",
        ),
        (
            "say(b'\\x02' + struct.pack('<II', 0, 1)) if flags & 2 else give()",
            "the picture's size is out of range",
        ),
        // More bytes than the size says: the rest is no answer.
        (
            "give()\nsay(b'\\x00' * 3) if flags & 2 else None",
            "its answer is none it may give",
        ),
    ] {
        let Some(setup) = setup(
            "an_answer_a_helper_may_not_give_ends_the_watching_at_once",
            body,
        ) else {
            return;
        };
        let error = loop {
            match setup.next().await {
                Ok(Shown::Frame(_)) => {}
                Ok(Shown::Key(_)) => panic!("a key picture alone"),
                Err(WatchError::Decoder(error)) => break error,
                Err(other) => panic!("{other:?}"),
            }
        };
        assert_eq!(error, DecodeError::Untrusted(why), "{body}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_helper_has_nothing_to_write_and_one_that_cannot_start_is_said() {
    let Some(mut setup) = setup(
        "the_helper_has_nothing_to_write_and_one_that_cannot_start_is_said",
        "def writes():\n    for path in ['new', os.environ['TMPDIR'] + '/new', '/tmp/new', sys.argv[2]]:\n        \
         try:\n            open(path, 'ab')\n            return 1\n        except OSError:\n            \
         pass\n    return 0\ngive(writes())",
    ) else {
        return;
    };
    assert_eq!(told(&*setup.frame().await).2, 0);
    setup.watch.halt();
    assert!(setup.camera.gone_within(Duration::from_secs(1)));
    // A library that is not the pinned one, and a helper that refuses the library.
    setup.tools.library = Arc::new(|| Err(DecodeError::Differs));
    assert_eq!(setup.decoder_error().await, DecodeError::Differs);
    setup.tools.library = Arc::new(|| Ok("/usr/bin/env".into()));
    std::fs::write(&setup.tools.helper, "#!/bin/sh\nexit 12\n").unwrap();
    assert_eq!(setup.decoder_error().await, DecodeError::LibraryRefused);
}

#[test]
fn three_bad_stretches_in_a_row_are_too_many_and_a_good_one_starts_the_count_anew() {
    let mut groups = Groups::default();
    // The first key picture has nothing behind it.
    assert!(!groups.key());
    for bad in [true, true, false, true, true] {
        if bad {
            groups.refused();
            groups.refused();
        }
        assert!(!groups.key());
    }
    groups.refused();
    assert!(groups.key());
}

/// The real helper (`HOTEND_TEST_DECODE`) with Cisco's library (`HOTEND_TEST_OPENH264`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs Cisco's library on this computer (HOTEND_TEST_OPENH264)"]
async fn the_real_helper_follows_a_moving_stream() {
    let Some(mut setup) = setup("the_real_helper_follows_a_moving_stream", "give()") else {
        return;
    };
    let given = |name: &str| {
        let path = std::env::var_os(name).unwrap_or_else(|| panic!("{name} names no file"));
        PathBuf::from(path).canonicalize().unwrap()
    };
    let library = given("HOTEND_TEST_OPENH264");
    setup.tools.library = Arc::new(move || Ok(library.clone()));
    setup.tools.helper = given("HOTEND_TEST_DECODE");
    setup.camera.plan.lock().unwrap().moving = true;
    let began = Instant::now();
    let (mut shown, mut oldest) = (0, Duration::ZERO);
    while began.elapsed() < Duration::from_secs(6) {
        let frame = setup.frame().await;
        assert_eq!((frame.width, frame.height), live_camera::SIZE.pixels());
        oldest = oldest.max(frame.arrived.elapsed().unwrap_or_default());
        shown += 1;
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
    let sent = setup.camera.seen.pictures.load(Ordering::SeqCst);
    println!("{sent} pictures sent, {shown} shown in 6 s, the oldest {oldest:?} old");
    assert!(sent >= 300);
    assert!(shown >= 60);
    assert!(oldest < Duration::from_secs(1));
    assert_eq!(setup.camera.connections(), 1);
    assert!(setup.helper_gone_within(Duration::from_secs(3)).await);
}

/// What the core does with a picture of the view's size after the helper, printed. Run it with
/// a release build for figures that mean something.
#[test]
#[ignore = "prints times"]
fn what_a_shown_picture_costs_the_core() {
    use base64::Engine as _;
    // A picture as a camera gives it: soft shapes with a little noise on every pixel.
    let (width, height) = (1024u32, 576u32);
    let mut noise = 7u32;
    let mut rgb = Vec::new();
    for y in 0..height {
        for x in 0..width {
            for channel in 0..3u32 {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let shape = (x / 5 + y / 3 + channel * 20) % 200
                    + u32::from((x / 90 + y / 70) % 2 == 0) * 40;
                rgb.push((shape + (noise >> 30)) as u8);
            }
        }
    }
    let rounds = 50;
    let (mut drawn, mut written, mut length) = (Duration::ZERO, Duration::ZERO, 0);
    for _ in 0..rounds {
        let began = Instant::now();
        let picture = crate::camera::png_of(width, height, &rgb).unwrap();
        drawn += began.elapsed();
        let began = Instant::now();
        length = base64::engine::general_purpose::STANDARD
            .encode(&picture.png)
            .len();
        written += began.elapsed();
    }
    println!(
        "{width}x{height}: PNG {:.1} ms, base64 {:.1} ms, {} KB of text",
        drawn.as_secs_f64() * 1000.0 / f64::from(rounds),
        written.as_secs_f64() * 1000.0 / f64::from(rounds),
        length / 1024
    );
}
