//! The camera's stream held open for the watch view: one connection, read by one thread,
//! which keeps only the newest whole key picture, and, while somebody decodes the stream, the
//! few pictures that wait for the decoder ([`super::pictures`]). It is the still client ([`super::still`])
//! that does not close after its first picture: the same checked address, certificate checks,
//! sign-in and requests ([`super::camera`]), and the same reading of the stream. This module
//! never decodes.
//!
//! - **Newest only.** A whole key picture replaces the one before it; nothing queues. A caller
//!   asks for one newer than the last it saw ([`HeldStream::next_after`]).
//! - **Held only while used.** A caller holds a [`Lease`] while it works with the stream. When
//!   no lease was held for [`HeldLimits::idle_for`], the connection closes. It closes too
//!   after [`HeldLimits::session_for`], when no byte came for [`HeldLimits::quiet_for`], when
//!   no whole key picture came for [`HeldLimits::key_for`], when the camera closes it, on any
//!   error, and when it is told to ([`HeldStream::halt`], or dropping it).
//! - **Nothing new is sent, with one exception.** When the camera's SETUP answer names a
//!   timeout for the session (RFC 2326 12.37), a signed-in OPTIONS for that session is sent on
//!   the same connection at half that time. Once the camera answers one with an error, none is
//!   sent again and the stream is read on. Without a named timeout nothing is sent after PLAY.
//! - **Bounded.** A picture is at most [`super::still::STILL_MAX_BYTES`]; at most
//!   [`BETWEEN_PICTURES_MAX`] of stream is read without a whole key picture.
//! - The access code is held by the reading thread, only while there are requests to sign, and
//!   wiped when dropped.

use std::io::ErrorKind;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use super::Trust;
use super::camera::{self, CameraTarget, Counter, Form, KeepAlive, Limits, Refusal};
use super::pictures::{Cutter, Queue, VideoPicture};
use super::still::{Collector, STILL_MAX_BYTES, Still, still_of};
use crate::secret::AccessCode;

/// The most stream bytes read without a whole key picture among them.
pub const BETWEEN_PICTURES_MAX: u64 = 64 * 1024 * 1024;
/// How long one read waits before the thread looks at its other duties.
const TICK: Duration = Duration::from_millis(100);
const USER_AGENT: &str = "hotend";

/// How long a held stream may last and may be silent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldLimits {
    /// Connecting (at most 5 s).
    pub connect_for: Duration,
    /// Without any byte from the camera.
    pub quiet_for: Duration,
    /// Without a whole key picture.
    pub key_for: Duration,
    /// Without a lease.
    pub idle_for: Duration,
    /// The whole session.
    pub session_for: Duration,
}

impl Default for HeldLimits {
    fn default() -> Self {
        Self {
            connect_for: Duration::from_secs(3),
            quiet_for: Duration::from_secs(5),
            key_for: Duration::from_secs(15),
            idle_for: Duration::from_secs(3),
            session_for: Duration::from_secs(600),
        }
    }
}

/// A whole key picture of a held stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyPicture {
    pub still: Still,
    /// Counts from 1 in its stream; skipped numbers were never asked for in time.
    pub number: u64,
    /// When its last byte was read.
    pub arrived: SystemTime,
}

/// Why a held stream ended. The connection is closed before this is said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldEnd {
    /// Nobody asked for a picture any more.
    Unused,
    /// The session reached its longest time.
    TimeUp,
    /// It was told to end.
    Halted,
    /// The camera closed the connection.
    ClosedByCamera,
    /// The stream failed.
    Failed(Refusal),
}

impl HeldEnd {
    /// One plain line.
    pub fn line(&self) -> String {
        match self {
            Self::Unused => "nobody asked for a picture any more".to_owned(),
            Self::TimeUp => "the connection reached its longest time".to_owned(),
            Self::Halted => "the connection was ended".to_owned(),
            Self::ClosedByCamera => camera::CLOSED.line(),
            Self::Failed(refusal) => refusal.line(),
        }
    }
}

#[derive(Debug)]
struct State {
    newest: Option<Arc<KeyPicture>>,
    /// Every picture, for a decoder.
    video: Queue,
    leases: usize,
    /// When the last lease ended (or the stream began).
    idle_since: Instant,
    halt: bool,
    /// The reading is over and the connection is being closed: no new lease.
    closing: bool,
    /// Set once the connection is closed, with how long the stream was read.
    end: Option<(HeldEnd, Duration)>,
}

#[derive(Debug)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// The right to keep the stream open; dropping it gives it back.
#[derive(Debug)]
pub struct Lease(Arc<Shared>);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.leases = state.leases.saturating_sub(1);
        state.idle_since = Instant::now();
    }
}

/// One held connection to the camera. Dropping it ends the connection soon after.
#[derive(Debug)]
pub struct HeldStream {
    shared: Arc<Shared>,
    reader: Mutex<Option<JoinHandle<()>>>,
}

impl HeldStream {
    /// Connects, signs in and starts the stream, then reads it on a thread of its own.
    /// Blocks until the stream is started or refused.
    pub fn open(
        target: &CameraTarget,
        trust: &Trust,
        code: AccessCode,
        limits: HeldLimits,
    ) -> Result<Self, Refusal> {
        if target.form() != Form::Rtsp {
            return Err(Refusal::Protocol(
                "the stream is held on the RTSP port only",
            ));
        }
        let setup = Limits {
            connect_for: limits.connect_for,
            ..Limits::default()
        }
        .held();
        let mut report = camera::PortReport::new(target.port(), Form::Rtsp);
        let mut link = camera::open(target, trust, setup, &mut report)?;
        // Interleaved frames that come before the PLAY answer are part of the stream.
        let mut pending = Vec::new();
        let started = {
            let mut counter = Counter::new(STILL_MAX_BYTES as u64, Some(&mut pending));
            camera::rtsp_start(
                &mut link,
                target,
                &code,
                &mut counter,
                &mut report,
                USER_AGENT,
            )
        };
        let started = match started {
            Ok(started) => started,
            Err(refusal) => {
                link.close();
                return Err(refusal);
            }
        };
        pending.append(&mut link.pending);
        let channel = report
            .transport
            .and_then(|t| t.channels)
            .map_or(0, |(rtp, _)| rtp);
        let mut collector = Collector::new(channel);
        collector.parameter_sets(&started.description);
        let now = Instant::now();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                newest: None,
                video: Queue::default(),
                leases: 0,
                idle_since: now,
                halt: false,
                closing: false,
                end: None,
            }),
            changed: Condvar::new(),
        });
        let mut reading = Reading {
            collector,
            cutter: Cutter::new(channel, &started.description),
            pending,
            keep_alive: started.keep_alive.map(|keep| (keep, code)),
            unanswered: 0,
            since_key: 0,
            number: 0,
            shared: Arc::clone(&shared),
        };
        let ending = Ending {
            shared: Arc::clone(&shared),
            opened: now,
            end: HeldEnd::Failed(Refusal::Protocol("reading the camera's stream stopped")),
        };
        let reader = std::thread::Builder::new()
            .name("camera-stream".to_owned())
            .spawn(move || {
                let mut ending = ending;
                ending.end = reading.read(&mut link, limits);
                // The access code goes before the connection does.
                drop(reading);
                ending.shared.state().closing = true;
                link.close();
            })
            .map_err(|_| Refusal::Protocol("the stream could not be read: no thread"))?;
        Ok(Self {
            shared,
            reader: Mutex::new(Some(reader)),
        })
    }

    /// Keeps the stream open while held; none once the stream is ending.
    pub fn lease(&self) -> Option<Lease> {
        let mut state = self.shared.state();
        if state.closing || state.end.is_some() {
            return None;
        }
        state.leases += 1;
        Some(Lease(Arc::clone(&self.shared)))
    }

    /// The newest key picture with a higher number than `number`, waiting for it at most
    /// `wait_for`; or why the stream ended. Blocks.
    pub fn next_after(&self, number: u64, wait_for: Duration) -> Result<Arc<KeyPicture>, HeldEnd> {
        let until = Instant::now() + wait_for;
        let mut state = self.shared.state();
        loop {
            // Of a stream that ended, the last picture may be old: its end is said instead.
            if !state.closing
                && let Some(newest) = state.newest.as_ref().filter(|p| p.number > number)
            {
                return Ok(Arc::clone(newest));
            }
            if let Some((end, _)) = &state.end {
                return Err(end.clone());
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(HeldEnd::Failed(Refusal::NoKeyPicture));
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// Keeps the stream's pictures for a decoder from now on, starting with the next key
    /// picture; what waited before is dropped.
    pub fn video_from_key(&self) {
        self.shared.state().video.start_at_key();
    }

    /// Keeps them no more.
    pub fn video_off(&self) {
        self.shared.state().video.off();
    }

    /// The next picture for the decoder, waiting for it at most `wait_for`; none when none came
    /// in that time; or why the stream ended. Every picture is given once, in order, and after
    /// a loss the next one given is a key picture. Blocks.
    pub fn next_video(&self, wait_for: Duration) -> Result<Option<VideoPicture>, HeldEnd> {
        let until = Instant::now() + wait_for;
        let mut state = self.shared.state();
        loop {
            if let Some((end, _)) = &state.end {
                return Err(end.clone());
            }
            if !state.closing
                && let Some(picture) = state.video.take()
            {
                return Ok(Some(picture));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }

    /// The newest picture's number; 0 before the first.
    pub fn newest(&self) -> u64 {
        self.shared.state().newest.as_ref().map_or(0, |p| p.number)
    }

    /// How long the stream was read, once it ended.
    pub fn lasted(&self) -> Option<Duration> {
        self.shared.state().end.as_ref().map(|(_, lasted)| *lasted)
    }

    /// Tells the stream to end; returns at once.
    pub fn halt(&self) {
        self.shared.state().halt = true;
    }

    /// Ends the stream and waits until its connection is closed. Blocks.
    pub fn close(&self) {
        self.halt();
        let reader = self.reader.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(reader) = reader {
            let _ = reader.join();
        }
        // Another caller may be the one that joins: the end is said after the close.
        let mut state = self.shared.state();
        while state.end.is_none() {
            state = self
                .shared
                .changed
                .wait(state)
                .unwrap_or_else(|p| p.into_inner());
        }
    }
}

impl Drop for HeldStream {
    fn drop(&mut self) {
        self.halt();
    }
}

/// Says the end when the reading thread is done, however it ends.
struct Ending {
    shared: Arc<Shared>,
    opened: Instant,
    end: HeldEnd,
}

impl Drop for Ending {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        state.closing = true;
        state.end = Some((self.end.clone(), self.opened.elapsed()));
        drop(state);
        self.shared.changed.notify_all();
    }
}

/// What the reading thread works with.
struct Reading {
    collector: Collector,
    cutter: Cutter,
    /// Bytes read and not yet a whole frame or answer.
    pending: Vec<u8>,
    keep_alive: Option<(KeepAlive, AccessCode)>,
    /// OPTIONS requests sent whose answer has not come.
    unanswered: u32,
    /// Stream bytes since the last whole key picture.
    since_key: u64,
    number: u64,
    shared: Arc<Shared>,
}

impl Reading {
    fn read(&mut self, link: &mut camera::Link, limits: HeldLimits) -> HeldEnd {
        let opened = Instant::now();
        let mut heard = opened;
        let mut last_key = opened;
        let mut kept_alive = opened;
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match self.take_whole() {
                Ok(true) => last_key = Instant::now(),
                Ok(false) => {}
                Err(refusal) => return HeldEnd::Failed(refusal),
            }
            let now = Instant::now();
            if let Some(end) = self.asked_to_end(limits.idle_for) {
                return end;
            }
            if now.duration_since(opened) >= limits.session_for {
                return HeldEnd::TimeUp;
            }
            if now.duration_since(heard) >= limits.quiet_for {
                return HeldEnd::Failed(Refusal::NoData);
            }
            if now.duration_since(last_key) >= limits.key_for {
                return HeldEnd::Failed(Refusal::NoKeyPicture);
            }
            if self.since_key > BETWEEN_PICTURES_MAX {
                return HeldEnd::Failed(Refusal::StillTooLarge);
            }
            if let Some((keep, code)) = self.keep_alive.as_mut()
                && now.duration_since(kept_alive) >= keep.every
            {
                kept_alive = now;
                if let Err(refusal) = keep.send(link, code) {
                    return if refusal == camera::CLOSED {
                        HeldEnd::ClosedByCamera
                    } else {
                        HeldEnd::Failed(refusal)
                    };
                }
                self.unanswered += 1;
            }
            match link.read_some(now + TICK, &mut buf) {
                Ok(0) => return HeldEnd::ClosedByCamera,
                Ok(n) => {
                    heard = Instant::now();
                    self.since_key += n as u64;
                    self.pending.extend_from_slice(&buf[..n]);
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(error) => {
                    return HeldEnd::Failed(Refusal::Tls(camera::tls_class(&error)));
                }
            }
        }
    }

    /// Whether the stream was told to end or nobody uses it. Under one lock with the mark that
    /// it closes, so that no lease is given to a stream that ends for want of one.
    fn asked_to_end(&self, idle_for: Duration) -> Option<HeldEnd> {
        let mut state = self.shared.state();
        let end = if state.halt {
            HeldEnd::Halted
        } else if state.leases == 0 && state.idle_since.elapsed() >= idle_for {
            HeldEnd::Unused
        } else {
            return None;
        };
        state.closing = true;
        Some(end)
    }

    /// Takes every whole interleaved frame, and every whole answer to an OPTIONS, off the
    /// front of `pending`. True when a whole key picture was among them.
    fn take_whole(&mut self) -> Result<bool, Refusal> {
        let mut at = 0;
        let mut found = false;
        while let Some(&first) = self.pending.get(at) {
            let rest = &self.pending[at..];
            if first == b'$' {
                if rest.len() < 4 {
                    break;
                }
                let size = 4 + usize::from(u16::from_be_bytes([rest[2], rest[3]]));
                if rest.len() < size {
                    break;
                }
                self.collector.feed(&rest[..size])?;
                let cuts = self.cutter.feed(&rest[..size]);
                if !cuts.is_empty() {
                    let arrived = SystemTime::now();
                    let mut state = self.shared.state();
                    for cut in cuts {
                        state.video.put(cut, arrived);
                    }
                    drop(state);
                    self.shared.changed.notify_all();
                }
                at += size;
                if let Some(picture) = self.collector.take() {
                    self.number += 1;
                    let still = still_of(picture, self.since_key);
                    self.since_key = 0;
                    found = true;
                    self.shared.state().newest = Some(Arc::new(KeyPicture {
                        still,
                        number: self.number,
                        arrived: SystemTime::now(),
                    }));
                    self.shared.changed.notify_all();
                }
            } else if self.unanswered > 0 {
                let Some((code, size)) = camera::whole_answer(rest)? else {
                    break;
                };
                at += size;
                self.unanswered -= 1;
                if code != 200 {
                    self.keep_alive = None;
                }
            } else {
                return Err(Refusal::Protocol(
                    "the camera's stream is not in interleaved frames",
                ));
            }
        }
        self.pending.drain(..at);
        Ok(found)
    }
}
