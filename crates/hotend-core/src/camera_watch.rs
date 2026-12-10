//! The watch view's one connection to the camera ([`crate::Core::camera_take_picture`] with
//! `watch`): a held stream (`hotend_printer::lan::held`) kept between the window's calls.
//!
//! - **One connection.** A connection is opened only with the camera's turn
//!   (`Inner::camera_turn`), and only after the one before it is closed. A print's check-in and
//!   a picture from Settings take the next key picture from the held stream while there is
//!   one ([`Watch::fresh`]), and open their own only when there is none.
//! - **Moving.** Every picture of the stream is decoded in order ([`crate::camera_video`]); a
//!   call gets the next one. When the decoder cannot follow the stream, calls get its key
//!   pictures alone for as long as the connection lasts ([`Shown::Key`]).
//! - **Only while asked.** The stream closes by itself a few seconds after the last call; the
//!   core ends it at once when the camera is switched off or the status link is gone.
//! - **Reopened quietly, once.** When the stream ended for no fault (its longest time, nobody
//!   asked), or the camera closed one that had run well, the same call opens a new one. Any
//!   other end, and a reopening that fails, is the call's error; the next call starts anew.

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hotend_printer::AccessCode;
use hotend_printer::ident::Serial;
use hotend_printer::lan::Trust;
use hotend_printer::lan::camera::{CameraTarget, Refusal};
use hotend_printer::lan::held::{HeldEnd, HeldLimits, HeldStream, KeyPicture, Lease};

use crate::camera::DecodeError;
use crate::camera_video::{End, Frame, Tools, Video};

/// The longest wait for one picture; the stream's own limits end it sooner.
const PICTURE_FOR: Duration = Duration::from_secs(30);

/// The times of the watch view's connection.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Times {
    pub(crate) held: HeldLimits,
    /// A stream the camera closed after at least this long had run well.
    pub(crate) ran_well: Duration,
    /// The longest wait for the camera's turn.
    pub(crate) turn_for: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            held: HeldLimits::default(),
            ran_well: Duration::from_secs(10),
            turn_for: Duration::from_secs(30),
        }
    }
}

/// What a connection needs. No `Debug`: it holds the access code.
pub(crate) struct Camera {
    pub(crate) who: (Ipv4Addr, Serial),
    pub(crate) target: CameraTarget,
    pub(crate) trust: Trust,
    pub(crate) code: AccessCode,
}

/// Why the watch view got no picture.
#[derive(Debug)]
pub(crate) enum WatchError<E> {
    /// A check-in kept the camera's turn too long.
    Busy,
    /// Something else Hotend needs is missing or failed.
    Setup(E),
    /// The camera gave none: one plain line.
    Camera(String),
    /// The decoder failed, though the camera sent pictures.
    Decoder(DecodeError),
}

struct Watched {
    who: (Ipv4Addr, Serial),
    stream: Arc<HeldStream>,
    /// The number of the last key picture given to the view.
    shown: AtomicU64,
    /// The stream's decoder, while one runs.
    video: Mutex<Option<Arc<Video>>>,
    /// The decoder could not follow this stream.
    key_pictures_only: AtomicBool,
}

impl Watched {
    /// The stream's decoder, started with `tools` when none runs.
    fn video(&self, tools: &Tools) -> Arc<Video> {
        let mut video = self.video.lock().unwrap_or_else(|e| e.into_inner());
        let running =
            video.get_or_insert_with(|| Arc::new(Video::start(&self.stream, tools.clone())));
        Arc::clone(running)
    }

    /// Lets `done` go, so that the next call starts another.
    fn forget(&self, done: &Arc<Video>) {
        let mut video = self.video.lock().unwrap_or_else(|e| e.into_inner());
        if video.as_ref().is_some_and(|now| Arc::ptr_eq(now, done)) {
            *video = None;
        }
    }
}

/// What a call of the view gets.
pub(crate) enum Shown {
    /// The next picture of the moving stream.
    Frame(Arc<Frame>),
    /// The next key picture, still to be decoded: the view shows key pictures alone.
    Key(Taken),
}

/// A picture of the held stream, and the lease that keeps the stream while it is worked on.
pub(crate) struct Taken {
    pub(crate) picture: Arc<KeyPicture>,
    _lease: Option<Lease>,
}

/// The held stream, when there is one.
#[derive(Default)]
pub(crate) struct Watch {
    slot: Mutex<Option<Arc<Watched>>>,
}

impl Watch {
    fn current(&self) -> Option<Arc<Watched>> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Closes `watched` and then takes it out of the slot.
    async fn clear(&self, watched: &Arc<Watched>) {
        let closing = Arc::clone(watched);
        let _ = tokio::task::spawn_blocking(move || closing.stream.close()).await;
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|now| Arc::ptr_eq(now, watched)) {
            *slot = None;
        }
    }

    /// Tells the held stream to end, when there is one; returns at once.
    pub(crate) fn halt(&self) {
        if let Some(watched) = self.current() {
            watched.stream.halt();
        }
    }

    /// The held stream of `who`, with a lease when it still runs.
    fn held(&self, who: &(Ipv4Addr, Serial)) -> Option<(Arc<Watched>, Option<Lease>)> {
        let watched = self.current().filter(|watched| watched.who == *who)?;
        let lease = watched.stream.lease();
        Some((watched, lease))
    }

    /// The next picture for the view: newer than the last one given, from the held stream,
    /// opened when there is none. `camera` is asked for each opening. Without `tools` for a
    /// decoder, and once it could not follow the stream, it is the next key picture.
    pub(crate) async fn next<E>(
        &self,
        turn: &tokio::sync::Mutex<()>,
        who: &(Ipv4Addr, Serial),
        times: Times,
        tools: Option<&Tools>,
        camera: impl Fn() -> Result<Camera, E>,
    ) -> Result<Shown, WatchError<E>> {
        let mut opened = false;
        loop {
            let (watched, lease) = match self.held(who) {
                Some(held) => held,
                None => {
                    let _turn = tokio::time::timeout(times.turn_for, turn.lock())
                        .await
                        .map_err(|_| WatchError::Busy)?;
                    // Another call may have opened one meanwhile.
                    match self.held(who) {
                        Some(held) => held,
                        None => {
                            // One of another printer: closed before this one opens.
                            if let Some(other) = self.current() {
                                self.clear(&other).await;
                            }
                            opened = true;
                            self.open(camera().map_err(WatchError::Setup)?, times, tools)
                                .await
                                .map_err(WatchError::Camera)?
                        }
                    }
                }
            };
            let end = match moving(&watched, tools).await {
                Some(Ok(frame)) => return Ok(Shown::Frame(frame)),
                Some(Err(End::Stream(end))) => end,
                Some(Err(End::Helper(error))) => return Err(WatchError::Decoder(error)),
                Some(Err(End::Late)) => HeldEnd::Failed(Refusal::NoKeyPicture),
                Some(Err(End::KeyPicturesOnly)) | None => {
                    let shown = watched.shown.load(Ordering::SeqCst);
                    match wait_after(&watched, shown).await {
                        Ok(picture) => {
                            watched.shown.fetch_max(picture.number, Ordering::SeqCst);
                            return Ok(Shown::Key(Taken {
                                picture,
                                _lease: lease,
                            }));
                        }
                        Err(end) => end,
                    }
                }
            };
            drop(lease);
            self.clear(&watched).await;
            let well = match end {
                HeldEnd::Unused | HeldEnd::TimeUp | HeldEnd::Halted => true,
                HeldEnd::ClosedByCamera => {
                    watched.stream.newest() > 0
                        && watched
                            .stream
                            .lasted()
                            .is_some_and(|lasted| lasted >= times.ran_well)
                }
                HeldEnd::Failed(_) => false,
            };
            // One opening a call: a new one that ends before its first picture is said.
            if !well || opened {
                return Err(WatchError::Camera(end.line()));
            }
        }
    }

    async fn open(
        &self,
        camera: Camera,
        times: Times,
        tools: Option<&Tools>,
    ) -> Result<(Arc<Watched>, Option<Lease>), String> {
        let Camera {
            who,
            target,
            trust,
            code,
        } = camera;
        let stream = tokio::task::spawn_blocking(move || {
            HeldStream::open(&target, &trust, code, times.held)
        })
        .await
        .map_err(|_| "the connection could not be started".to_owned())?
        .map_err(|refusal| refusal.line())?;
        let lease = stream.lease();
        let watched = Arc::new(Watched {
            who,
            stream: Arc::new(stream),
            shown: AtomicU64::new(0),
            video: Mutex::default(),
            key_pictures_only: AtomicBool::new(false),
        });
        // At once, so that the stream's first key picture is not missed.
        if let Some(tools) = tools {
            watched.video(tools);
        }
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&watched));
        Ok((watched, lease))
    }

    /// The next key picture of the held stream to arrive from now on, for a check-in or a
    /// picture from Settings; none when no stream is held, or the held one ended first (its
    /// connection is closed then). The caller has the camera's turn.
    pub(crate) async fn fresh(&self, who: &(Ipv4Addr, Serial)) -> Option<Taken> {
        let watched = self.current()?;
        if watched.who == *who
            && let Some(lease) = watched.stream.lease()
        {
            let newest = watched.stream.newest();
            if let Ok(picture) = wait_after(&watched, newest).await {
                return Some(Taken {
                    picture,
                    _lease: Some(lease),
                });
            }
        }
        self.clear(&watched).await;
        None
    }
}

/// The next picture of the moving stream; none when the view shows key pictures alone.
async fn moving(watched: &Watched, tools: Option<&Tools>) -> Option<Result<Arc<Frame>, End>> {
    let tools = tools?;
    if watched.key_pictures_only.load(Ordering::SeqCst) {
        return None;
    }
    let video = watched.video(tools);
    let given = video.next(PICTURE_FOR).await;
    if let Err(end) = &given {
        if *end == End::KeyPicturesOnly {
            watched.key_pictures_only.store(true, Ordering::SeqCst);
        }
        watched.forget(&video);
    }
    Some(given)
}

/// Waits off the async threads.
async fn wait_after(watched: &Arc<Watched>, number: u64) -> Result<Arc<KeyPicture>, HeldEnd> {
    let waiting = Arc::clone(watched);
    tokio::task::spawn_blocking(move || waiting.stream.next_after(number, PICTURE_FOR))
        .await
        .unwrap_or(Err(HeldEnd::Halted))
}

#[cfg(test)]
#[path = "camera_watch_tests.rs"]
pub(crate) mod tests;
