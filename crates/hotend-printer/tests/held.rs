//! The held stream against a stand-in camera on loopback, inside this process. Nothing here
//! leaves the machine, and the H.264 is written by test code ([`h264`]).
#![cfg(feature = "lan-status")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "support/h264.rs"]
mod h264;
#[path = "support/live_camera.rs"]
mod live_camera;
#[path = "support/stand_in.rs"]
mod stand_in;

use std::time::{Duration, Instant};

use hotend_printer::lan::camera::Refusal;
use hotend_printer::lan::held::{HeldEnd, HeldLimits, HeldStream};
use live_camera::{Fate, LiveCamera, Options, Plan};
use stand_in::{BASIC, header};

const WAIT: Duration = Duration::from_secs(20);

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

fn open(camera: &LiveCamera, limits: HeldLimits) -> HeldStream {
    HeldStream::open(&camera.target(), &camera.trust(), camera.code(), limits).unwrap()
}

/// The end of the stream, once the pictures before it are read past.
fn end_of(stream: &HeldStream) -> HeldEnd {
    let mut number = 0;
    loop {
        match stream.next_after(number, WAIT) {
            Ok(picture) => number = picture.number,
            Err(end) => return end,
        }
    }
}

#[test]
fn one_connection_gives_picture_after_picture_and_a_slow_caller_gets_the_newest() {
    let camera = LiveCamera::start(Plan::default());
    let stream = open(&camera, HeldLimits::default());
    let _lease = stream.lease().unwrap();
    let first = stream.next_after(0, WAIT).unwrap();
    let second = stream.next_after(first.number, WAIT).unwrap();
    assert!(second.number > first.number);
    assert!(second.arrived > first.arrived);
    assert_ne!(second.still.annex_b, first.still.annex_b);
    assert_eq!(second.still.slices, 3);
    // A decoder that takes five intervals: the pictures between are never seen.
    std::thread::sleep(ms(550));
    let asked = Instant::now();
    let late = stream.next_after(second.number, WAIT).unwrap();
    assert!(asked.elapsed() < ms(90), "a newer picture was there");
    assert!(late.number >= second.number + 4, "{}", late.number);
    assert_eq!(late.number, stream.newest());
    assert_eq!(camera.connections(), 1);
    // No timeout was named: nothing is sent after PLAY.
    let methods: Vec<String> = camera
        .seen
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter_map(|r| r.split_whitespace().next().map(str::to_owned))
        .collect();
    assert_eq!(methods, ["DESCRIBE", "DESCRIBE", "SETUP", "PLAY"]);
}

#[test]
fn pictures_come_at_the_cameras_own_pace() {
    for (every, pictures) in [(1_000, 3), (10_000, 2)] {
        let camera = LiveCamera::start(Plan {
            key_every: ms(every),
            ..Plan::default()
        });
        let stream = open(&camera, HeldLimits::default());
        let _lease = stream.lease().unwrap();
        let mut last = stream.next_after(0, WAIT).unwrap();
        for _ in 1..pictures {
            let next = stream.next_after(last.number, WAIT).unwrap();
            let gap = next.arrived.duration_since(last.arrived).unwrap();
            assert!(gap >= ms(every - 300), "{gap:?}");
            assert!(gap <= ms(every + 1_500), "{gap:?}");
            last = next;
        }
        assert_eq!(camera.connections(), 1);
    }
}

#[test]
fn a_stall_garbage_a_close_and_the_longest_time_each_end_it_with_their_own_word() {
    let short = HeldLimits {
        quiet_for: ms(700),
        ..HeldLimits::default()
    };
    let no_frames = Refusal::Protocol("the camera's stream is not in interleaved frames");
    for (fate, limits, expected) in [
        (
            Fate::Stalls(ms(300)),
            short,
            HeldEnd::Failed(Refusal::NoData),
        ),
        (
            Fate::Garbage(ms(300)),
            HeldLimits::default(),
            HeldEnd::Failed(no_frames),
        ),
        (
            Fate::Closes(ms(300)),
            HeldLimits::default(),
            HeldEnd::ClosedByCamera,
        ),
        (
            Fate::Streams,
            HeldLimits {
                session_for: ms(500),
                ..HeldLimits::default()
            },
            HeldEnd::TimeUp,
        ),
    ] {
        let camera = LiveCamera::start(Plan {
            fate,
            ..Plan::default()
        });
        let stream = open(&camera, limits);
        let _lease = stream.lease().unwrap();
        assert_eq!(end_of(&stream), expected);
        assert!(stream.newest() >= 1, "pictures came before the end");
        assert!(stream.lease().is_none(), "an ended stream gives no lease");
        assert!(stream.lasted().unwrap() >= ms(200));
        assert!(camera.gone_within(ms(500)), "{fate:?}: still connected");
        assert_eq!(camera.connections(), 1, "it is not opened again by itself");
    }
}

#[test]
fn a_stream_without_key_pictures_ends_by_time_or_by_size() {
    let camera = LiveCamera::start(Plan {
        fate: Fate::Floods,
        ..Plan::default()
    });
    let stream = open(
        &camera,
        HeldLimits {
            key_for: ms(500),
            ..HeldLimits::default()
        },
    );
    let _lease = stream.lease().unwrap();
    assert!(matches!(
        end_of(&stream),
        HeldEnd::Failed(Refusal::NoKeyPicture | Refusal::StillTooLarge)
    ));
    assert_eq!(stream.newest(), 0);
}

#[test]
fn it_closes_soon_after_the_last_lease_and_stays_while_one_is_held() {
    let camera = LiveCamera::start(Plan::default());
    let stream = open(
        &camera,
        HeldLimits {
            idle_for: ms(600),
            ..HeldLimits::default()
        },
    );
    let lease = stream.lease().unwrap();
    std::thread::sleep(ms(1_200));
    assert!(stream.lasted().is_none(), "held, it stays");
    drop(lease);
    // Asked again in time, it stays too.
    std::thread::sleep(ms(300));
    drop(stream.lease().unwrap());
    std::thread::sleep(ms(400));
    assert!(stream.lasted().is_none());
    assert!(camera.gone_within(ms(1_500)), "closed for want of a lease");
    assert!(stream.lease().is_none());
    assert_eq!(
        stream.next_after(stream.newest(), WAIT),
        Err(HeldEnd::Unused)
    );
}

#[test]
fn it_ends_when_told_to_and_when_dropped() {
    let camera = LiveCamera::start(Plan::default());
    let stream = open(&camera, HeldLimits::default());
    let _lease = stream.lease().unwrap();
    stream.next_after(0, WAIT).unwrap();
    stream.close();
    assert_eq!(end_of(&stream), HeldEnd::Halted);
    assert!(camera.gone_within(ms(300)));
    let again = open(&camera, HeldLimits::default());
    let _held = again.lease().unwrap();
    drop(again);
    assert!(camera.gone_within(ms(1_000)), "dropped, it closes");
}

#[test]
fn a_named_timeout_is_kept_alive_with_a_signed_options_at_half_its_time() {
    let camera = LiveCamera::start(Plan {
        session: "77;timeout=1",
        expires: Some(ms(1_000)),
        ..Plan::default()
    });
    let stream = open(&camera, HeldLimits::default());
    let _lease = stream.lease().unwrap();
    std::thread::sleep(ms(2_700));
    assert!(stream.lasted().is_none(), "the session did not run out");
    let first = stream.newest();
    stream.next_after(first, WAIT).unwrap();
    let sent = camera.requests("OPTIONS");
    assert!((3..=6).contains(&sent.len()), "{}", sent.len());
    let mut last = 4;
    for request in &sent {
        assert_eq!(header(request, "session"), Some("77"));
        assert_eq!(header(request, "authorization"), Some(BASIC));
        let sequence: u32 = header(request, "cseq").unwrap().parse().unwrap();
        assert_eq!(sequence, last + 1);
        last = sequence;
    }
    assert_eq!(camera.connections(), 1);
}

#[test]
fn a_refused_options_is_not_sent_again_and_the_stream_goes_on() {
    let camera = LiveCamera::start(Plan {
        session: "77; Timeout=1",
        options: Options::Refuse(501),
        ..Plan::default()
    });
    let stream = open(&camera, HeldLimits::default());
    let _lease = stream.lease().unwrap();
    std::thread::sleep(ms(1_800));
    assert_eq!(camera.requests("OPTIONS").len(), 1);
    stream.next_after(stream.newest(), WAIT).unwrap();
    assert!(stream.lasted().is_none());
}

#[test]
fn an_options_that_is_never_answered_does_not_disturb_the_stream() {
    let camera = LiveCamera::start(Plan {
        session: "77;timeout=1",
        options: Options::Silent,
        ..Plan::default()
    });
    let stream = open(&camera, HeldLimits::default());
    let _lease = stream.lease().unwrap();
    std::thread::sleep(ms(1_300));
    stream.next_after(stream.newest(), WAIT).unwrap();
    assert!(stream.lasted().is_none());
}

#[test]
fn a_refused_start_leaves_no_connection() {
    let camera = LiveCamera::start(Plan {
        session: "",
        ..Plan::default()
    });
    let refused = HeldStream::open(
        &camera.target(),
        &camera.trust(),
        camera.code(),
        HeldLimits::default(),
    );
    assert!(matches!(refused, Err(Refusal::Protocol(_))));
    assert!(camera.gone_within(ms(1_000)));
}
