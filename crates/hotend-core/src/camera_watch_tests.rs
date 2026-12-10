//! The watch view's connection against a stand-in camera on loopback (the printer layer's
//! `tests/support`), inside this process. Nothing here leaves the machine.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::{Duration, Instant};

use hotend_printer::ident::Serial;
use hotend_printer::lan::held::HeldLimits;

use super::*;

#[path = "../../hotend-printer/tests/support/h264.rs"]
mod h264;
#[path = "../../hotend-printer/tests/support/live_camera.rs"]
pub(crate) mod live_camera;
#[path = "../../hotend-printer/tests/support/stand_in.rs"]
pub(crate) mod stand_in;

use live_camera::{Fate, LiveCamera, Plan};

type Turn = tokio::sync::Mutex<()>;

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

fn who() -> (Ipv4Addr, Serial) {
    (Ipv4Addr::LOCALHOST, Serial::new(stand_in::SERIAL).unwrap())
}

fn times() -> Times {
    Times {
        held: HeldLimits {
            idle_for: ms(600),
            ..HeldLimits::default()
        },
        ran_well: ms(300),
        turn_for: ms(5_000),
    }
}

async fn next(
    watch: &Watch,
    turn: &Turn,
    camera: &LiveCamera,
    times: Times,
) -> Result<Taken, WatchError<()>> {
    let shown = watch
        .next(turn, &who(), times, None, || {
            Ok(Camera {
                who: who(),
                target: camera.target(),
                trust: camera.trust(),
                code: camera.code(),
            })
        })
        .await?;
    Ok(key(shown))
}

/// A key picture: what the view gets without a decoder for the stream.
fn key(shown: Shown) -> Taken {
    match shown {
        Shown::Key(taken) => taken,
        Shown::Frame(_) => panic!("there is no decoder"),
    }
}

/// The picture's number, or what went wrong.
async fn number(watch: &Watch, turn: &Turn, camera: &LiveCamera, times: Times) -> u64 {
    match next(watch, turn, camera, times).await {
        Ok(taken) => taken.picture.number,
        Err(error) => panic!("{error:?}"),
    }
}

fn line(result: Result<Taken, WatchError<()>>) -> String {
    match result {
        Err(WatchError::Camera(line)) => line,
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("a picture came"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_call_gets_a_newer_picture_over_one_connection_that_closes_after_the_last() {
    let camera = LiveCamera::start(Plan::default());
    let (watch, turn) = (Watch::default(), Turn::default());
    let mut last = 0;
    for _ in 0..5 {
        let given = number(&watch, &turn, &camera, times()).await;
        assert!(given > last);
        last = given;
    }
    assert_eq!(camera.connections(), 1);
    // The view was closed: no call comes, and the connection goes.
    assert!(camera.gone_within(ms(1_500)));
    // Opened again later, it starts a new one without a word.
    number(&watch, &turn, &camera, times()).await;
    assert_eq!((camera.connections(), camera.most_open()), (2, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_being_worked_on_keeps_the_connection() {
    let camera = LiveCamera::start(Plan::default());
    let (watch, turn) = (Watch::default(), Turn::default());
    let Ok(taken) = next(&watch, &turn, &camera, times()).await else {
        panic!("no picture");
    };
    tokio::time::sleep(ms(1_200)).await;
    let first = taken.picture.number;
    drop(taken);
    let after = number(&watch, &turn, &camera, times()).await;
    assert!(after >= first + 8, "the old ones are skipped");
    assert_eq!(camera.connections(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_in_takes_the_next_picture_of_the_held_stream() {
    let camera = LiveCamera::start(Plan::default());
    let (watch, turn) = (Watch::default(), Turn::default());
    assert!(watch.fresh(&who()).await.is_none(), "nothing is held yet");
    let shown = number(&watch, &turn, &camera, times()).await;
    let _turn = turn.lock().await;
    let who = who();
    let (check_in, view) = tokio::join!(watch.fresh(&who), number(&watch, &turn, &camera, times()));
    // The check-in has the turn, and the view goes on all the same.
    assert!(check_in.unwrap().picture.number > shown);
    assert!(view > shown);
    assert_eq!((camera.connections(), camera.most_open()), (1, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_check_in_after_the_stream_ended_finds_its_connection_closed() {
    let camera = LiveCamera::start(Plan {
        fate: Fate::Stalls(ms(200)),
        ..Plan::default()
    });
    let (watch, turn) = (Watch::default(), Turn::default());
    let mut times = times();
    times.held.quiet_for = ms(500);
    number(&watch, &turn, &camera, times).await;
    let _turn = turn.lock().await;
    tokio::time::sleep(ms(300)).await;
    assert!(watch.fresh(&who()).await.is_none());
    assert!(camera.gone_within(ms(300)), "its own one may open now");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_view_waits_for_the_turn_to_open_and_says_so_when_it_is_kept() {
    let camera = LiveCamera::start(Plan::default());
    let (watch, turn) = (Watch::default(), Turn::default());
    let held = turn.lock().await;
    let mut short = times();
    short.turn_for = ms(200);
    assert!(matches!(
        next(&watch, &turn, &camera, short).await,
        Err(WatchError::Busy)
    ));
    assert_eq!(camera.connections(), 0);
    drop(held);
    number(&watch, &turn, &camera, short).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_longest_time_and_a_camera_that_closes_a_good_stream_are_not_said() {
    let mut up = times();
    up.held.session_for = ms(500);
    for (fate, times) in [(Fate::Streams, up), (Fate::Closes(ms(500)), times())] {
        let camera = LiveCamera::start(Plan {
            fate,
            ..Plan::default()
        });
        let (watch, turn) = (Watch::default(), Turn::default());
        let until = Instant::now() + ms(1_900);
        while Instant::now() < until {
            number(&watch, &turn, &camera, times).await;
        }
        assert!(camera.connections() >= 3, "{}", camera.connections());
        assert_eq!(camera.most_open(), 1, "never two at once");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_runs_out_without_a_named_timeout_is_opened_again() {
    // The camera closes after a while and never said it would: nothing is sent, and the view
    // goes on over a new connection.
    let camera = LiveCamera::start(Plan {
        expires: Some(ms(500)),
        ..Plan::default()
    });
    let (watch, turn) = (Watch::default(), Turn::default());
    let until = Instant::now() + ms(10_000);
    while camera.connections() < 3 && Instant::now() < until {
        number(&watch, &turn, &camera, times()).await;
    }
    assert!(camera.connections() >= 3);
    assert!(camera.requests("OPTIONS").is_empty());
    assert_eq!(camera.most_open(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fault_is_said_and_the_next_call_starts_anew() {
    let camera = LiveCamera::start(Plan {
        fate: Fate::Garbage(ms(150)),
        ..Plan::default()
    });
    let (watch, turn) = (Watch::default(), Turn::default());
    number(&watch, &turn, &camera, times()).await;
    let said = loop {
        match next(&watch, &turn, &camera, times()).await {
            Ok(_) => {}
            other => break line(other),
        }
    };
    assert_eq!(said, "the camera's stream is not in interleaved frames");
    assert_eq!(camera.connections(), 1, "a fault is not opened over");
    camera.plan.lock().unwrap().fate = Fate::Streams;
    number(&watch, &turn, &camera, times()).await;
    assert_eq!((camera.connections(), camera.most_open()), (2, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_camera_that_closes_at_once_is_said_and_not_asked_over_and_over() {
    let camera = LiveCamera::start(Plan {
        fate: Fate::Closes(ms(0)),
        ..Plan::default()
    });
    let (watch, turn) = (Watch::default(), Turn::default());
    for calls in 1..=2 {
        let said = line(next(&watch, &turn, &camera, times()).await);
        assert_eq!(said, "the camera closed the connection");
        assert_eq!(camera.connections(), calls);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn told_to_end_it_ends_and_another_printer_finds_the_connection_closed() {
    let camera = LiveCamera::start(Plan::default());
    let (watch, turn) = (Watch::default(), Turn::default());
    watch.halt();
    let taken = next(&watch, &turn, &camera, times()).await;
    assert!(taken.is_ok());
    watch.halt();
    assert!(camera.gone_within(ms(500)), "a lease does not keep it");
    drop(taken);
    number(&watch, &turn, &camera, times()).await;
    let other = (
        Ipv4Addr::LOCALHOST,
        Serial::new("20P0TEST00000005").unwrap(),
    );
    assert!(watch.fresh(&other).await.is_none());
    assert!(camera.gone_within(ms(100)), "closed before another opens");
}

// ---- the core's calls ---------------------------------------------------------------------

/// A secret store in memory that counts how often a secret is read.
#[derive(Debug, Default)]
struct Counting {
    inner: crate::secrets::MemorySecretStore,
    reveals: std::sync::atomic::AtomicUsize,
}

impl crate::secrets::SecretStore for Counting {
    fn set(
        &self,
        name: &str,
        secret: crate::secrets::Secret,
    ) -> Result<(), crate::secrets::SecretError> {
        self.inner.set(name, secret)
    }
    fn delete(&self, name: &str) -> Result<(), crate::secrets::SecretError> {
        self.inner.delete(name)
    }
    fn is_set(&self, name: &str) -> Result<bool, crate::secrets::SecretError> {
        self.inner.is_set(name)
    }
    fn reveal(
        &self,
        name: &str,
        token: &crate::secrets::RevealToken,
    ) -> Result<Option<crate::secrets::Secret>, crate::secrets::SecretError> {
        self.reveals.fetch_add(1, Ordering::SeqCst);
        self.inner.reveal(name, token)
    }
}

/// A core with the stand-in camera's access code stored.
async fn core(dir: &std::path::Path) -> (crate::Core, Arc<Counting>) {
    let secrets = Arc::new(Counting::default());
    let core = crate::Core::open(crate::CoreConfig {
        data_dir: Some(dir.join("data")),
        secrets: crate::SecretBackend::Custom(secrets.clone()),
        runtime: Some(crate::PythonRuntime {
            python: dir.join("no-python"),
            read_only: Vec::new(),
        }),
        config_dir: Some(dir.join("config")),
        ..Default::default()
    })
    .await
    .unwrap();
    core.printer_lan_key_set(stand_in::CODE.into())
        .await
        .unwrap();
    (core, secrets)
}

/// The next picture as the core asks for it, with the stand-in as the linked printer.
async fn asked(
    core: &crate::Core,
    camera: &LiveCamera,
    times: Times,
) -> Result<u64, WatchError<crate::CoreError>> {
    let ready = |_opening| {
        let (ip, serial) = who();
        let trust = camera.trust();
        Ok(crate::printer_lan::StillLink { ip, serial, trust })
    };
    core.camera_watch_next(camera.port, times, None, ready)
        .await
        .map(|shown| key(shown).picture.number)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_access_code_is_read_once_for_a_connection_not_for_each_picture() {
    let camera = LiveCamera::start(Plan::default());
    let dir = tempfile::tempdir().unwrap();
    let (core, secrets) = core(dir.path()).await;
    let before = secrets.reveals.load(Ordering::SeqCst);
    let read = || secrets.reveals.load(Ordering::SeqCst) - before;
    let next = || asked(&core, &camera, times());
    let mut last = 0;
    for _ in 0..5 {
        let given = next().await.unwrap();
        assert!(given > last);
        last = given;
    }
    assert_eq!((camera.connections(), read()), (1, 1));
    // A new connection reads it again.
    assert!(camera.gone_within(ms(1_500)));
    assert!(next().await.is_ok());
    assert_eq!((camera.connections(), read()), (2, 2));
    // Deleted: the connection opened with it ends, and the next call says what is missing.
    core.printer_lan_key_delete().await.unwrap();
    assert!(camera.gone_within(ms(1_000)));
    let Err(WatchError::Setup(missing)) = next().await else {
        panic!("no access code, no picture");
    };
    assert!(missing.to_string().contains("no access code"), "{missing}");
    assert_eq!(camera.connections(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_camera_kept_by_a_check_in_writes_no_audit_line_and_other_failures_do() {
    let camera = LiveCamera::start(Plan::default());
    let dir = tempfile::tempdir().unwrap();
    let (core, secrets) = core(dir.path()).await;
    let before = secrets.reveals.load(Ordering::SeqCst);
    let lines = || {
        core.store_for_tests()
            .audit_times("camera", 0)
            .unwrap()
            .len()
    };
    let audited = lines();
    let mut short = times();
    short.turn_for = ms(100);
    let turn = core.camera_turn_for_tests();
    let busy = asked(&core, &camera, short).await.unwrap_err();
    assert!(matches!(busy, WatchError::Busy));
    assert_eq!(
        core.camera_watch_refused(busy).to_string(),
        crate::camera::CAMERA_BUSY
    );
    assert_eq!(lines(), audited, "nothing is counted");
    assert_eq!(secrets.reveals.load(Ordering::SeqCst), before);
    assert_eq!(camera.connections(), 0);
    drop(turn);

    let failed = core.camera_watch_refused(WatchError::Camera("it said no".to_owned()));
    assert_eq!(
        failed.to_string(),
        "The camera gave no picture: it said no."
    );
    assert_eq!(lines(), audited + 1);
}
