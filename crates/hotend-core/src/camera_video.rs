//! The watch view's moving picture: every picture of the held stream
//! (`hotend_printer::lan::held`) decoded in order by one helper that runs as long as the
//! connection does, and only as many handed to the window as it asks for.
//!
//! - **One helper a connection.** `hotend-decode --stream <library>` in the sandbox's `decoder`
//!   profile, with no writable folder at all: pictures go in over its stdin and come back over
//!   its stdout. The library is hashed here when a helper starts, and by the helper before it
//!   loads it: once a connection, not for each picture. Dropping [`Video`] ends the helper.
//! - **In step.** One picture is written and its answer read before the next, each within
//!   [`Tools::answer_for`]. The answer is a closed list of status bytes ([`status`]); a size is
//!   checked against fixed bounds and then exactly that many bytes are read. Anything else
//!   ends the watching: such a helper is not started again.
//! - **Newest wins.** A picture is reduced and handed over only while a call waits for one and
//!   it is (almost) the newest there is; there is one place for it, never a row.
//! - **It ends plainly.** A helper that dies or stops answering is started once more, from the
//!   next key picture. When the decoder refuses something in [`BAD_GROUPS`] key pictures'
//!   stretches in a row, this camera's moving picture does not work here: the view goes on
//!   with key pictures alone ([`End::KeyPicturesOnly`]) and says so.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use hotend_printer::lan::held::{HeldEnd, HeldStream};
use hotend_printer::lan::pictures::VideoPicture;
use hotend_sandbox::{Limits, Policy, Profile};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout};

use crate::camera::{DecodeError, MAX_STILL_BYTES, SMALL_SIDE, helper_refusal, sandbox_class};

/// The helper's argument that asks for the stream mode.
const STREAM: &str = "--stream";
/// The flags of a picture written to the helper; `hotend-decode` has the same numbers.
const KEY: u8 = 1;
const WANTED: u8 = 2;
/// The helper's limits that differ from its profile's: it lives as long as a connection may
/// (10 minutes), and a little longer.
const WALL_SECONDS: u64 = 660;
const CPU_SECONDS: u64 = 600;
/// The longest a helper may take to start and load the library.
const START_FOR: Duration = Duration::from_secs(10);
/// The longest one answer may take.
pub(crate) const ANSWER_FOR: Duration = Duration::from_secs(5);
/// How long a helper whose input was closed may take to end by itself.
const LEAVE_FOR: Duration = Duration::from_millis(500);
/// How long one wait for the stream's next picture is, so that an end is noticed.
const TICK: Duration = Duration::from_millis(250);
/// After this many stretches in a row (a key picture and those up to the next) with a refused
/// picture, only key pictures are shown.
pub(crate) const BAD_GROUPS: u32 = 3;

/// The helper's status bytes, a closed list; `hotend-decode` defines the same numbers.
mod status {
    pub const READY: u8 = 1;
    pub const PICTURE: u8 = 2;
    pub const DECODED: u8 = 3;
    pub const NOTHING: u8 = 4;
    pub const REFUSED: u8 = 5;
}

/// What a helper needs to start.
#[derive(Clone)]
pub(crate) struct Tools {
    /// Checks the library, now, and says where it is.
    pub(crate) library: Arc<dyn Fn() -> Result<PathBuf, DecodeError> + Send + Sync>,
    pub(crate) helper: PathBuf,
    /// Where the helper's empty folder is made.
    pub(crate) jobs: PathBuf,
    pub(crate) answer_for: Duration,
}

/// A decoded picture: checked sizes and exactly their RGB bytes.
pub(crate) struct Frame {
    /// Counts from 1.
    pub(crate) number: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgb: Vec<u8>,
    /// When the picture arrived from the camera.
    pub(crate) arrived: SystemTime,
}

/// Why no more pictures come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum End {
    /// The stream ended.
    Stream(HeldEnd),
    /// The decoder cannot follow this stream; key pictures alone still work.
    KeyPicturesOnly,
    /// The helper failed.
    Helper(DecodeError),
    /// No picture came in the time given.
    Late,
}

#[derive(Default)]
struct State {
    newest: Option<Arc<Frame>>,
    end: Option<End>,
}

/// The running decoder of one held stream.
pub(crate) struct Video {
    state: tokio::sync::watch::Receiver<State>,
    waiting: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Video {
    fn drop(&mut self) {
        // The helper goes with the task that holds it.
        self.task.abort();
    }
}

/// One call that waits for a picture.
struct Waiting(Arc<AtomicUsize>);

impl Drop for Waiting {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Video {
    /// Starts decoding `stream`, from its next key picture on.
    pub(crate) fn start(stream: &Arc<HeldStream>, tools: Tools) -> Self {
        let (sender, state) = tokio::sync::watch::channel(State::default());
        let waiting = Arc::new(AtomicUsize::new(0));
        stream.video_from_key();
        let pump = Pump {
            stream: Arc::clone(stream),
            tools,
            waiting: Arc::clone(&waiting),
            state: sender,
            number: 0,
            groups: Groups::default(),
        };
        Self {
            state,
            waiting,
            task: tokio::spawn(pump.run()),
        }
    }

    /// The next picture decoded from now on.
    pub(crate) async fn next(&self, wait_for: Duration) -> Result<Arc<Frame>, End> {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let _waiting = Waiting(Arc::clone(&self.waiting));
        let mut state = self.state.clone();
        let seen = number_of(&state.borrow());
        let changed = state.wait_for(|now| now.end.is_some() || number_of(now) > seen);
        match tokio::time::timeout(wait_for, changed).await {
            Err(_) => Err(End::Late),
            Ok(Err(_)) => Err(End::Helper(DecodeError::Failed)),
            Ok(Ok(now)) => match (&now.end, &now.newest) {
                (Some(end), _) => Err(end.clone()),
                (None, Some(frame)) => Ok(Arc::clone(frame)),
                (None, None) => Err(End::Helper(DecodeError::Failed)),
            },
        }
    }
}

fn number_of(state: &State) -> u64 {
    state.newest.as_ref().map_or(0, |frame| frame.number)
}

/// Counts the stretches in a row in which the decoder refused something.
#[derive(Debug, Default)]
struct Groups {
    in_row: u32,
    begun: bool,
    bad: bool,
}

impl Groups {
    /// A key picture begins a stretch; whether [`BAD_GROUPS`] bad ones lie behind it.
    fn key(&mut self) -> bool {
        if self.begun {
            self.in_row = if self.bad { self.in_row + 1 } else { 0 };
        }
        self.begun = true;
        self.bad = false;
        self.in_row >= BAD_GROUPS
    }

    fn refused(&mut self) {
        self.bad = true;
    }
}

struct Pump {
    stream: Arc<HeldStream>,
    tools: Tools,
    waiting: Arc<AtomicUsize>,
    state: tokio::sync::watch::Sender<State>,
    number: u64,
    groups: Groups,
}

impl Pump {
    async fn run(mut self) {
        let mut started_again = false;
        let end = loop {
            match self.decode().await {
                // Dead or silent: once more, with a new helper.
                End::Helper(DecodeError::Failed | DecodeError::Limits) if !started_again => {
                    started_again = true;
                    self.stream.video_from_key();
                }
                end => break end,
            }
        };
        self.stream.video_off();
        self.state.send_modify(|state| state.end = Some(end));
    }

    /// Feeds one helper until the stream, the helper or the trying ends.
    async fn decode(&mut self) -> End {
        let mut helper = match Helper::start(&self.tools).await {
            Ok(helper) => helper,
            Err(error) => return End::Helper(error),
        };
        // When the pictures arrived whose decoded ones are still to come: the decoder may hold
        // one back.
        let mut arrived = VecDeque::new();
        loop {
            let stream = Arc::clone(&self.stream);
            let next = tokio::task::spawn_blocking(move || stream.next_video(TICK)).await;
            let picture = match next {
                Ok(Ok(Some(picture))) => picture,
                Ok(Ok(None)) => continue,
                Ok(Err(end)) => {
                    helper.leave().await;
                    return End::Stream(end);
                }
                Err(_) => return End::Stream(HeldEnd::Halted),
            };
            if picture.key && self.groups.key() {
                helper.leave().await;
                return End::KeyPicturesOnly;
            }
            let wanted = picture.behind <= 1 && self.waiting.load(Ordering::SeqCst) > 0;
            let answer = helper.decode(&picture, wanted);
            let answer = match tokio::time::timeout(self.tools.answer_for, answer).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(Broken::Untrusted(why))) => {
                    return End::Helper(DecodeError::Untrusted(why));
                }
                Ok(Err(Broken::Gone)) => return End::Helper(helper.why().await),
                Err(_) => return End::Helper(DecodeError::Limits),
            };
            arrived.push_back(picture.arrived);
            if arrived.len() > 2 {
                arrived.pop_front();
            }
            match answer {
                Answer::Nothing => {}
                Answer::Refused => {
                    self.groups.refused();
                    arrived.clear();
                }
                Answer::Decoded => {
                    arrived.pop_front();
                }
                Answer::Picture { width, height, rgb } => {
                    self.number += 1;
                    let frame = Arc::new(Frame {
                        number: self.number,
                        width,
                        height,
                        rgb,
                        arrived: arrived.pop_front().unwrap_or(picture.arrived),
                    });
                    self.state.send_modify(|state| state.newest = Some(frame));
                }
            }
        }
    }
}

enum Answer {
    Nothing,
    Refused,
    Decoded,
    Picture {
        width: u32,
        height: u32,
        rgb: Vec<u8>,
    },
}

enum Broken {
    /// The helper's end of a pipe is closed.
    Gone,
    /// It said something it may not say.
    Untrusted(&'static str),
}

impl From<std::io::Error> for Broken {
    fn from(_: std::io::Error) -> Self {
        Self::Gone
    }
}

/// A running helper. Dropping it kills the launcher, and the launcher's watchdog what it
/// started.
struct Helper {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
    /// Its empty folder, removed with it.
    _job: tempfile::TempDir,
}

impl Helper {
    async fn start(tools: &Tools) -> Result<Self, DecodeError> {
        let mut helper = {
            let tools = tools.clone();
            let runtime = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(move || {
                let _entered = runtime.enter();
                Self::spawn(&tools)
            })
            .await
            .map_err(|_| DecodeError::Failed)??
        };
        match tokio::time::timeout(START_FOR, helper.output.read_u8()).await {
            Err(_) => Err(DecodeError::Limits),
            Ok(Ok(status::READY)) => Ok(helper),
            Ok(Ok(_)) => Err(DecodeError::Untrusted("it did not say that it is ready")),
            Ok(Err(_)) => Err(helper.why().await),
        }
    }

    fn spawn(tools: &Tools) -> Result<Self, DecodeError> {
        let library = (tools.library)()?;
        let job = tempfile::Builder::new()
            .prefix("camera-")
            .tempdir_in(&tools.jobs)
            .map_err(|_| DecodeError::Failed)?;
        let policy = policy(job.path(), &library, &tools.helper);
        let arguments = [std::ffi::OsStr::new(STREAM), library.as_os_str()];
        let command = hotend_sandbox::command(&policy, &tools.helper, arguments)
            .map_err(|e| DecodeError::Sandbox(sandbox_class(&e)))?;
        let mut child = tokio::process::Command::from(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| DecodeError::Failed)?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(DecodeError::Failed);
        };
        Ok(Self {
            child,
            input,
            output,
            _job: job,
        })
    }

    /// One picture in, its answer out.
    async fn decode(&mut self, picture: &VideoPicture, wanted: bool) -> Result<Answer, Broken> {
        let length = u32::try_from(picture.annex_b.len())
            .ok()
            .filter(|length| *length as usize <= MAX_STILL_BYTES)
            .ok_or(Broken::Untrusted("the picture is too large for it"))?;
        let mut head = length.to_le_bytes().to_vec();
        head.push((if picture.key { KEY } else { 0 }) | (if wanted { WANTED } else { 0 }));
        self.input.write_all(&head).await?;
        self.input.write_all(&picture.annex_b).await?;
        self.input.flush().await?;
        match self.output.read_u8().await? {
            status::NOTHING => Ok(Answer::Nothing),
            status::REFUSED => Ok(Answer::Refused),
            status::DECODED if !wanted => Ok(Answer::Decoded),
            status::PICTURE if wanted => {
                let width = self.output.read_u32_le().await?;
                let height = self.output.read_u32_le().await?;
                if !(1..=SMALL_SIDE).contains(&width) || !(1..=SMALL_SIDE).contains(&height) {
                    return Err(Broken::Untrusted("the picture's size is out of range"));
                }
                let mut rgb = vec![0; width as usize * height as usize * 3];
                self.output.read_exact(&mut rgb).await?;
                Ok(Answer::Picture { width, height, rgb })
            }
            _ => Err(Broken::Untrusted("its answer is none it may give")),
        }
    }

    /// Why a helper whose pipe closed is gone, by its exit code.
    async fn why(&mut self) -> DecodeError {
        match tokio::time::timeout(LEAVE_FOR, self.child.wait()).await {
            Ok(Ok(status)) => helper_refusal(status.code()).unwrap_or(DecodeError::Failed),
            _ => DecodeError::Failed,
        }
    }

    /// Closes its input, at which it ends by itself; killed when it does not.
    async fn leave(self) {
        let Self {
            mut child,
            input,
            output: _output,
            _job,
        } = self;
        drop(input);
        let _ = tokio::time::timeout(LEAVE_FOR, child.wait()).await;
    }
}

/// The `decoder` profile for as long as a connection lasts, with nothing to write.
fn policy(job: &Path, library: &Path, helper: &Path) -> Policy {
    let limits = Limits {
        wall_seconds: WALL_SECONDS,
        cpu_seconds: CPU_SECONDS,
        ..Profile::Decoder.default_limits()
    };
    Policy::new(Profile::Decoder, job)
        .job_read_only()
        .limits(limits)
        .read_only(library)
        .read_only(helper)
}

#[cfg(test)]
#[path = "camera_video_tests.rs"]
mod tests;
