//! The printer camera's operations on the core ([`crate::camera`], [`crate::camera_stills`]):
//! the decoder's state, one picture on a person's click, and the stills of a followed print,
//! taken by one queue of its own so that the printer's status link never waits on the camera.

use std::path::PathBuf;
use std::sync::{Arc, Weak};

use super::{Core, CoreError, Inner};
use crate::agent::{ReviewAnswer, ReviewInput, RunRequest};
use crate::camera_check::{self, CheckRecord};
use crate::camera_stills::{self, PrintCameraPictures, StillEntry, StillRequest, StillSender};
use crate::camera_video::{ANSWER_FOR, Tools};
use crate::camera_watch::{Camera, Shown, Times, WatchError};
use crate::egress::Effort;
use crate::printer_lan::{StillInputs, StillLink};
use crate::redraw::{Redrawn, Sides};
use crate::store::NewAudit;

/// How long the still client may take to connect to the camera.
const CONNECT_FOR: std::time::Duration = std::time::Duration::from_secs(3);
/// The longest one look of the AI check may take before it is stopped.
const LOOK_WALL: std::time::Duration = std::time::Duration::from_secs(180);

/// The provider and model a look goes to.
struct LookModel {
    kind: crate::egress::ProviderKind,
    model: String,
}

/// Runs a blocking reading of the camera's record off the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, camera_stills::StillError> + Send + 'static,
) -> Option<T> {
    tokio::task::spawn_blocking(work)
        .await
        .ok()
        .and_then(Result::ok)
}

/// What a still needs before the camera is asked: the helper and the printer's details.
struct Ready {
    helper: PathBuf,
    inputs: StillInputs,
}

/// A still taken and drawn again, and what the camera sent for it.
struct Shot {
    drawn: Redrawn,
    still_bytes: usize,
    slices: usize,
    /// When the still arrived from the camera.
    taken_at_ms: i64,
}

/// A moment as the store keeps it.
fn at_ms(time: std::time::SystemTime) -> i64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or_else(crate::util::now_ms)
}

/// The camera at the linked printer's address, on `port`.
fn camera_of(inputs: StillInputs, port: u16) -> Result<Camera, CoreError> {
    let StillInputs {
        link: StillLink { ip, serial, trust },
        code,
    } = inputs;
    let target = hotend_printer::lan::camera::CameraTarget::new(
        ip,
        port,
        serial.clone(),
        hotend_printer::lan::camera::Form::Rtsp,
    )
    .map_err(|_| {
        CoreError::NotConfigured("The saved printer address is not on your own network.".to_owned())
    })?;
    Ok(Camera {
        who: (ip, serial),
        target,
        trust,
        code,
    })
}

/// The refusal of a printer link that is not set up, in its own sentence.
fn not_set_up(sentence: &str) -> CoreError {
    CoreError::NotConfigured(sentence.to_owned())
}

/// The line for a camera that gave no picture.
fn no_picture(line: &str) -> CoreError {
    CoreError::InvalidInput(format!("The camera gave no picture: {line}."))
}

/// The AI check's worker: one look at a time, in the order the stills were kept, for as
/// long as the core is open.
async fn look_worker(
    inner: Weak<Inner>,
    mut queue: tokio::sync::mpsc::UnboundedReceiver<(StillRequest, String)>,
) {
    while let Some((request, sha256)) = queue.recv().await {
        let Some(inner) = inner.upgrade() else {
            return;
        };
        Box::pin(Core { inner }.camera_look(&request, &sha256)).await;
    }
}

/// The queue's worker: one check-in at a time, for as long as the core is open.
async fn still_worker(
    inner: Weak<Inner>,
    mut queue: tokio::sync::mpsc::UnboundedReceiver<StillRequest>,
) {
    while let Some(request) = queue.recv().await {
        let Some(inner) = inner.upgrade() else {
            return;
        };
        Core { inner }.camera_check_in(request).await;
    }
}

impl Core {
    /// `camera_decoder_status`: where the camera's video decoder stands, its file hashed now
    /// ([`crate::camera`]).
    pub async fn camera_decoder_status(&self) -> Result<crate::camera::CameraDecoder, CoreError> {
        let data = self.inner.data.clone();
        let status = tokio::task::spawn_blocking(move || crate::camera::CameraDecoder::of(&data))
            .await
            .map_err(|error| CoreError::Setup(error.to_string()))?;
        Ok(self.with_look_cost(status))
    }

    /// The decoder's state with what one look of the AI check costs with the model chosen now.
    fn with_look_cost(
        &self,
        mut status: crate::camera::CameraDecoder,
    ) -> crate::camera::CameraDecoder {
        status.look_cost = self
            .inner
            .modeler
            .settings()
            .ok()
            .and_then(|settings| settings.provider)
            .filter(|provider| crate::review::offered(provider.kind))
            .map(|provider| camera_check::cost_sentence(provider.kind, &provider.model));
        status
    }

    /// `camera_decoder_fetch`: fetches Cisco's OpenH264 decoder and Cisco's licence for it
    /// into the data folder ([`crate::camera_fetch`]): from Cisco's two addresses only, over
    /// HTTPS, no redirect, each answer under a cap; the packed file and the unpacked library
    /// must both be the pinned ones, or nothing is kept. Audited, with the reason when it
    /// fails. Only a person's own click calls it.
    pub async fn camera_decoder_fetch(&self) -> Result<crate::camera::CameraDecoder, CoreError> {
        let data = self.inner.data.clone();
        if let Err(error) = crate::camera_fetch::fetch_decoder(&data).await {
            self.camera_audit(
                "decoder_fetch",
                None,
                "failed",
                serde_json::json!({"reason": error.sentence()}),
            );
            return Err(CoreError::InvalidInput(error.sentence()));
        }
        self.camera_audit(
            "decoder_fetch",
            Some(crate::camera::OPENH264_SHA256.to_owned()),
            "ok",
            serde_json::json!({}),
        );
        self.camera_decoder_status().await
    }

    /// `camera_decoder_licence`: Cisco's licence for its decoder as fetched with it, to show
    /// before and beside the decoder; `None` while it is not fetched.
    pub async fn camera_decoder_licence(&self) -> Result<Option<String>, CoreError> {
        let data = self.inner.data.clone();
        tokio::task::spawn_blocking(move || crate::camera_fetch::licence_text(&data))
            .await
            .map_err(|error| CoreError::Setup(error.to_string()))
    }

    /// `camera_decoder_remove`: removes the fetched decoder and its licence; audited. Fetch it
    /// again to use the camera.
    pub async fn camera_decoder_remove(&self) -> Result<crate::camera::CameraDecoder, CoreError> {
        // The watch view's helper has it open.
        self.inner.camera_watch.halt();
        let data = self.inner.data.clone();
        let status = tokio::task::spawn_blocking(move || {
            crate::camera::remove_decoder(&data).map(|()| crate::camera::CameraDecoder::of(&data))
        })
        .await
        .map_err(|error| CoreError::Setup(error.to_string()))?
        .map_err(|_| {
            CoreError::InvalidInput("The video decoder could not be removed.".to_owned())
        })?;
        self.camera_audit("decoder_remove", None, "ok", serde_json::json!({}));
        Ok(self.with_look_cost(status))
    }

    /// `camera_take_picture`: one still from the linked printer's camera, now: taken by the
    /// receive-only still client (`hotend_printer::lan::still`), decoded by the helper in the
    /// sandbox and drawn again by the engine like a picked picture ([`crate::camera`]). Needs
    /// the camera switched on in Settings, the decoder fetched and unchanged, and the printer
    /// linked with its status being read. The redrawn preview is returned and stored nowhere;
    /// nothing is sent anywhere. Audited by sizes. A print's scheduled still goes first: while
    /// one is being taken this is refused with [`crate::camera::CAMERA_BUSY`], and nothing is counted.
    ///
    /// With `watch`, for the watch view, the core holds one read-only connection for as long as
    /// the view keeps asking (`crate::camera_watch`) and one helper that decodes every picture
    /// of it (`crate::camera_video`): each call returns the next picture, reduced by the
    /// helper and written as a PNG by the core, without the engine; or the next key picture
    /// when the decoder cannot follow the stream, and says so. The access code is read, and
    /// the decoder hashed, only to open a connection.
    pub async fn camera_take_picture(
        &self,
        watch: bool,
    ) -> Result<crate::camera::CameraPicture, CoreError> {
        let settings = self.inner.modeler.settings()?;
        if !settings.camera.enabled {
            self.inner.camera_watch.halt();
            return Err(CoreError::NotConfigured(
                "Switch the camera on in Settings, Printer, first.".to_owned(),
            ));
        }
        if watch {
            return Box::pin(self.camera_watch_picture())
                .await
                .map_err(|error| self.camera_watch_refused(error));
        }
        let Ok(_turn) = self.inner.camera_turn.try_lock() else {
            return Err(CoreError::NotConfigured(
                crate::camera::CAMERA_BUSY.to_owned(),
            ));
        };
        let shot = match self.camera_ready() {
            Ok(ready) => Box::pin(self.camera_shot(ready)).await,
            Err(error) => Err(error),
        };
        let shot = match shot {
            Ok(shot) => {
                self.picture_audit(
                    "ok",
                    || Some(shot.drawn.preview.sha256.clone()),
                    serde_json::json!({
                        "still_bytes": shot.still_bytes,
                        "slices": shot.slices,
                        "width": shot.drawn.normal.width,
                        "height": shot.drawn.normal.height,
                    }),
                );
                shot
            }
            Err(error) => {
                self.picture_audit(
                    "failed",
                    || None,
                    serde_json::json!({"why": error.to_string()}),
                );
                return Err(error);
            }
        };
        Ok(crate::camera::CameraPicture {
            width: shot.drawn.normal.width,
            height: shot.drawn.normal.height,
            preview_png_base64: {
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD.encode(&shot.drawn.preview.bytes)
            },
            taken_at_ms: shot.taken_at_ms,
            key_pictures_only: false,
        })
    }

    /// The watch view's next picture: from the held connection, reduced, and shown only.
    async fn camera_watch_picture(
        &self,
    ) -> Result<crate::camera::CameraPicture, WatchError<CoreError>> {
        let data = self.inner.data.clone();
        let tools = Tools {
            library: Arc::new(move || crate::camera::checked_decoder(&data)),
            helper: crate::camera::helper_path()
                .map_err(|error| WatchError::Setup(CoreError::NotConfigured(error.sentence())))?,
            jobs: self.inner.data.jobs_dir(),
            answer_for: ANSWER_FOR,
        };
        let shown = self
            .camera_watch_next(
                hotend_printer::lan::camera::RTSP_PORT,
                Times::default(),
                Some(&tools),
                |opening| self.camera_watch_ready(opening),
            )
            .await?;
        let (small, arrived, key_pictures_only) = match shown {
            Shown::Frame(frame) => {
                let arrived = frame.arrived;
                let small = tokio::task::spawn_blocking(move || {
                    crate::camera::png_of(frame.width, frame.height, &frame.rgb)
                })
                .await
                .unwrap_or(Err(crate::camera::DecodeError::Failed))
                .map_err(WatchError::Decoder)?;
                (small, arrived, false)
            }
            Shown::Key(taken) => {
                let still = &taken.picture.still.annex_b;
                let small = crate::camera::decode_small(&self.inner.data, &tools.helper, still)
                    .await
                    .map_err(WatchError::Decoder)?;
                (small, taken.picture.arrived, true)
            }
        };
        // Hashed only for a line that is written.
        self.picture_audit(
            "ok",
            || Some(crate::util::sha256_hex(&small.png)),
            serde_json::json!({
                "width": small.width,
                "height": small.height,
                "watch": true,
                "key_pictures_only": key_pictures_only,
            }),
        );
        Ok(crate::camera::CameraPicture {
            width: small.width,
            height: small.height,
            preview_png_base64: {
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD.encode(&small.png)
            },
            taken_at_ms: at_ms(arrived),
            key_pictures_only,
        })
    }

    /// The next picture of the held connection to the camera on `port`. `ready` checks what a
    /// picture needs, on every call, and is told whether a connection is about to be opened;
    /// the access code is read only then.
    pub(crate) async fn camera_watch_next(
        &self,
        port: u16,
        times: Times,
        tools: Option<&Tools>,
        ready: impl Fn(bool) -> Result<StillLink, CoreError>,
    ) -> Result<Shown, WatchError<CoreError>> {
        let watch = &self.inner.camera_watch;
        let link = ready(false).map_err(|error| {
            watch.halt();
            WatchError::Setup(error)
        })?;
        let who = (link.ip, link.serial);
        watch
            .next(&self.inner.camera_turn, &who, times, tools, || {
                // Checked again: the turn may have been waited for.
                let link = ready(true)?;
                let code = self.inner.lan.still_code().map_err(not_set_up)?;
                camera_of(StillInputs { link, code }, port)
            })
            .await
    }

    /// What the watch view checks on every call: the link and that the printer's status is
    /// being read; and before a connection is opened the decoder, hashed, and the helper. The
    /// access code is not read.
    fn camera_watch_ready(&self, opening: bool) -> Result<StillLink, CoreError> {
        if opening {
            self.camera_tools()?;
        }
        let link = self.inner.lan.still_link().map_err(not_set_up)?;
        self.camera_connected()?;
        Ok(link)
    }

    /// The watch view's error for the person. Audited, except that the camera was kept by a
    /// print's scheduled still: then nothing was tried.
    pub(crate) fn camera_watch_refused(&self, error: WatchError<CoreError>) -> CoreError {
        let error = match error {
            WatchError::Busy => {
                return CoreError::NotConfigured(crate::camera::CAMERA_BUSY.to_owned());
            }
            WatchError::Setup(error) => error,
            WatchError::Camera(line) => no_picture(&line),
            WatchError::Decoder(error) => CoreError::InvalidInput(error.sentence()),
        };
        self.picture_audit(
            "failed",
            || None,
            serde_json::json!({"why": error.to_string(), "watch": true}),
        );
        error
    }

    /// `print_camera_pictures`: the camera's stills of a print, oldest first, with their
    /// previews, and whether the camera rests for it ([`crate::camera_stills`]).
    pub async fn print_camera_pictures(
        &self,
        job_id: &str,
    ) -> Result<PrintCameraPictures, CoreError> {
        self.inner.prints.job(job_id)?;
        let data = self.inner.data.clone();
        let job_id = job_id.to_owned();
        Ok(
            tokio::task::spawn_blocking(move || camera_stills::list(&data, &job_id))
                .await
                .map_err(|error| CoreError::Setup(error.to_string()))??,
        )
    }

    /// `print_camera_pictures_delete`: removes every still of a print and the camera's record
    /// of it; audited. Returns what is left: nothing.
    pub async fn print_camera_pictures_delete(
        &self,
        job_id: &str,
    ) -> Result<PrintCameraPictures, CoreError> {
        let data = self.inner.data.clone();
        let id = job_id.to_owned();
        let (removed, left) = tokio::task::spawn_blocking(move || {
            let removed = camera_stills::remove_all(&data, &id)?;
            camera_stills::list(&data, &id).map(|left| (removed, left))
        })
        .await
        .map_err(|error| CoreError::Setup(error.to_string()))??;
        self.camera_audit(
            "stills_delete",
            None,
            "ok",
            serde_json::json!({"job": job_id, "removed": removed}),
        );
        Ok(left)
    }

    /// The camera queue's sending end, for a follower of the printer: the worker starts with
    /// the first call and ends with the core.
    pub(super) fn still_sender(&self) -> StillSender {
        self.inner
            .camera_queue
            .get_or_init(|| {
                let (sender, queue) = tokio::sync::mpsc::unbounded_channel();
                tokio::spawn(still_worker(Arc::downgrade(&self.inner), queue));
                sender
            })
            .clone()
    }

    /// One check-in of a followed print: nothing while the camera is off, not set up or not
    /// connected, or rests for the print; else a still, tried once more when it fails, kept
    /// with the print, and a failure counted. Audited either way. Never touches the print or
    /// the status link.
    async fn camera_check_in(&self, request: StillRequest) {
        let Ok(settings) = self.inner.modeler.settings() else {
            return;
        };
        if !settings.camera.enabled {
            return;
        }
        let data = self.inner.data.clone();
        if camera_stills::resting(&data, &request.job_id).unwrap_or(true) {
            return;
        }
        // Waits for a picture now to end (a few seconds at most); held only while the camera
        // is asked, not while the still is kept or looked at.
        let turn = self.inner.camera_turn.lock().await;
        let mut outcome = None;
        for _ in 0..2 {
            // Not set up or not connected: nothing was tried, so nothing is counted.
            let Ok(ready) = self.camera_ready() else {
                return;
            };
            match Box::pin(self.camera_shot(ready)).await {
                Ok(shot) => {
                    outcome = Some(Ok(shot));
                    break;
                }
                Err(error) => outcome = Some(Err(error)),
            }
        }
        drop(turn);
        let Some(outcome) = outcome else {
            return;
        };
        let moment = serde_json::to_value(request.moment).unwrap_or_default();
        match outcome {
            Ok(shot) => {
                let sha256 = shot.drawn.normal.sha256.clone();
                let kept = {
                    let request = request.clone();
                    tokio::task::spawn_blocking(move || {
                        camera_stills::keep(&data, &request, &shot.drawn)
                    })
                    .await
                };
                let (outcome, why) = match &kept {
                    Ok(Ok(_)) => ("ok", None),
                    Ok(Err(error)) => ("not_kept", Some(error.to_string())),
                    Err(error) => ("not_kept", Some(error.to_string())),
                };
                self.camera_audit(
                    "still",
                    Some(sha256.clone()),
                    outcome,
                    serde_json::json!({
                        "job": request.job_id,
                        "moment": moment,
                        "layer": request.layer,
                        "why": why,
                    }),
                );
                if matches!(kept, Ok(Ok(true))) {
                    self.camera_after_kept(request.clone(), sha256);
                }
            }
            Err(error) => {
                let job_id = request.job_id.clone();
                let rested =
                    tokio::task::spawn_blocking(move || camera_stills::failed(&data, &job_id))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or(false);
                self.camera_audit(
                    "still",
                    None,
                    "failed",
                    serde_json::json!({
                        "job": request.job_id,
                        "moment": moment,
                        "layer": request.layer,
                        "why": error.to_string(),
                        "rested": rested,
                    }),
                );
            }
        }
    }

    /// Hands a still just kept to the AI check's own queue; returns at once.
    fn camera_after_kept(&self, request: StillRequest, sha256: String) {
        let sender = self.inner.look_queue.get_or_init(|| {
            let (sender, queue) = tokio::sync::mpsc::unbounded_channel();
            tokio::spawn(look_worker(Arc::downgrade(&self.inner), queue));
            sender
        });
        let _ = sender.send((request, sha256));
    }

    /// The AI check of a still just kept ([`crate::camera_check`]): nothing unless the camera
    /// and its AI check are on, a provider that takes pictures and a model are chosen, and the
    /// still is due a look by the print's number of looks. Else one request to the person's
    /// model, tried once more when the provider failed; the look is kept with the still,
    /// counted and audited, and a reading worth a look or a problem is told to the window.
    /// Never touches the print.
    async fn camera_look(&self, request: &StillRequest, sha256: &str) {
        let Ok(settings) = self.inner.modeler.settings() else {
            return;
        };
        let camera = &settings.camera;
        let Some(provider) = settings.provider.clone() else {
            return;
        };
        if !camera.enabled || !camera.ai_check || !crate::review::offered(provider.kind) {
            return;
        }
        let data = self.inner.data.clone();
        let job_id = request.job_id.clone();
        let Some(done) = blocking({
            let (data, job_id) = (data.clone(), job_id.clone());
            move || camera_stills::looks(&data, &job_id)
        })
        .await
        else {
            return;
        };
        let budget = camera.ai_checks_per_print;
        if !camera_check::due(
            request.moment,
            request.layer,
            request.total_layers,
            done,
            budget,
        ) {
            return;
        }
        let Ok(job) = self.inner.prints.job(&job_id) else {
            return;
        };
        let Some(entries) = blocking({
            let (data, job_id) = (data.clone(), job_id.clone());
            move || camera_stills::entries(&data, &job_id)
        })
        .await
        else {
            return;
        };
        let Some(at) = entries.iter().position(|entry| entry.sha256 == sha256) else {
            return;
        };
        let overview: Vec<StillEntry> = if request.moment == camera_stills::Moment::End {
            let earlier = &entries[..at];
            camera_check::overview_picks(earlier)
                .into_iter()
                .map(|n| earlier[n].clone())
                .collect()
        } else {
            Vec::new()
        };
        let pictures = Box::pin(self.look_pictures(&job_id, sha256, &overview)).await;
        let Some((now, sent_side, overview_png)) = pictures else {
            self.camera_audit(
                "look",
                Some(sha256.to_owned()),
                "not_sent",
                serde_json::json!({"job": job_id, "why": "the picture could not be drawn again"}),
            );
            return;
        };
        let sent_bytes = now.len() as u64;
        let mut images = vec![("now".to_owned(), now)];
        let overview_stills = match overview_png {
            Some(png) => {
                images.push(("overview".to_owned(), png));
                overview.len()
            }
            None => 0,
        };
        let text = camera_check::input_text(
            request.moment,
            request.layer,
            request.total_layers,
            overview_stills,
        );
        let model = LookModel {
            kind: provider.kind,
            model: provider.model.clone(),
        };
        let mut tried = 0;
        let (outcome, reading, usage) = loop {
            tried += 1;
            let answer = Box::pin(self.look_once(&job, &model, &text, images.clone())).await;
            let (outcome, reading, usage) = match answer {
                Ok(answer) => {
                    let (outcome, reading) = camera_check::outcome_of(&answer);
                    (outcome, reading, answer.usage)
                }
                Err(_) => ("provider_error", None, serde_json::json!({})),
            };
            if outcome != "provider_error" || tried == 2 {
                break (outcome, reading, usage);
            }
        };
        let record = CheckRecord {
            outcome: outcome.to_owned(),
            reading,
            provider: provider.kind.as_str().to_owned(),
            model: provider.model.clone(),
            sent_side,
            sent_bytes,
            overview_stills: overview_stills as u32,
            usage,
            at_ms: crate::util::now_ms(),
        };
        let kept = blocking({
            let (data, job_id, sha256, record) = (
                data.clone(),
                job_id.clone(),
                sha256.to_owned(),
                record.clone(),
            );
            move || camera_stills::record_look(&data, &job_id, &sha256, record)
        })
        .await
        .unwrap_or(false);
        self.camera_audit(
            "look",
            Some(sha256.to_owned()),
            outcome,
            serde_json::json!({
                "job": job_id,
                "tried": tried,
                "kept": kept,
                "provider": record.provider,
                "model": record.model,
                "sent_side": sent_side,
                "sent_bytes": sent_bytes,
                "overview_stills": overview_stills,
                "reading": record.reading.as_ref().map(|r| (r.reading.clone(), r.kind.clone())),
            }),
        );
        let worth_telling = record.reading.as_ref().is_some_and(|r| r.reading != "fine");
        if kept && worth_telling {
            let _ = self.inner.events.send(crate::printing::CoreEvent::Print {
                job_id: job.id.clone(),
                project_id: job.project_id.clone(),
                simulated: false,
                event: crate::printing::PrintEvent::CameraLook {
                    sha256: sha256.to_owned(),
                    look: camera_stills::Look::of(record),
                },
            });
        }
    }

    /// The pictures of a look: the still drawn again as a PNG of
    /// [`camera_check::CHECK_SIDE`] pixels, smaller until it fits under
    /// [`camera_check::MAX_SENT_BYTES`], with the long side it has; and for the end's look the
    /// overview of the earlier stills, three by three, drawn the same way.
    async fn look_pictures(
        &self,
        job_id: &str,
        sha256: &str,
        overview: &[StillEntry],
    ) -> Option<(Vec<u8>, u32, Option<Vec<u8>>)> {
        let data = self.inner.data.clone();
        let normal = |sha: String| {
            let (data, job_id) = (data.clone(), job_id.to_owned());
            blocking(move || camera_stills::normal_form(&data, &job_id, &sha))
        };
        let now = normal(sha256.to_owned()).await.flatten()?;
        let (now, side) = self.fitted(vec![now.bytes]).await?;
        let mut tiles = Vec::new();
        for entry in overview {
            if let Some(Some(drawn)) = normal(entry.sha256.clone()).await {
                tiles.push(drawn.bytes);
            }
        }
        let overview = if tiles.len() >= 2 && tiles.len() == overview.len() {
            self.fitted(tiles).await.map(|(png, _)| png)
        } else {
            None
        };
        Some((now, side, overview))
    }

    /// One picture, or tiles laid out in one, drawn again at the check's sides in turn until
    /// its PNG fits; the PNG and its long side.
    async fn fitted(&self, pictures: Vec<Vec<u8>>) -> Option<(Vec<u8>, u32)> {
        let jobs = self.inner.modeler.jobs();
        let scope = crate::jobs::JobScope::default();
        for side in camera_check::CHECK_SIDES {
            let sides = Sides {
                side,
                fine_side: side,
                preview_side: side,
            };
            let drawn = if pictures.len() == 1 {
                crate::redraw::redraw(jobs, &scope, pictures[0].clone(), sides).await
            } else {
                crate::redraw::redraw_tiles(
                    jobs,
                    &scope,
                    pictures.clone(),
                    camera_check::OVERVIEW_COLUMNS,
                    sides,
                )
                .await
            };
            let drawn = drawn.ok()?;
            if drawn.preview.bytes.len() <= camera_check::MAX_SENT_BYTES {
                let long = drawn.preview.width.max(drawn.preview.height);
                return Some((drawn.preview.bytes, long));
            }
        }
        None
    }

    /// One request of a look, on the review path: the fixed instructions, the text and the
    /// pictures, nothing else; stopped after [`LOOK_WALL`] (or the review path's shorter
    /// limit).
    async fn look_once(
        &self,
        job: &crate::printing::PrintJob,
        model: &LookModel,
        text: &str,
        images: Vec<(String, Vec<u8>)>,
    ) -> Result<ReviewAnswer, CoreError> {
        let inner = &self.inner;
        let chat_id = inner.store.version_chat(&job.project_id, job.version)?;
        let run_id = crate::util::new_id();
        let grant = inner
            .egress
            .begin_run_with_effort(
                &run_id,
                Some(&job.project_id),
                model.kind,
                &model.model,
                None,
                Some(Effort::Low),
            )
            .await?;
        let request = RunRequest {
            run_id: run_id.clone(),
            project_id: job.project_id.clone(),
            chat_id,
            provider: model.kind,
            model: model.model.clone(),
            base_url: grant.base_url.to_owned(),
            egress_token: grant.token,
            history: Vec::new(),
            user_text: String::new(),
            design: Default::default(),
            max_turns: 1,
            research: serde_json::Value::Null,
            research_tools: false,
            web: None,
            max_output_tokens: camera_check::CHECK_MAX_TOKENS.min(grant.max_output_tokens),
            brief: None,
            review: Some(ReviewInput {
                instructions: camera_check::CAMERA_CHECK_PROMPT.to_owned(),
                text: text.to_owned(),
                images,
                thinking_level: None,
            }),
            pictures: crate::agent::RunPictures::default(),
            fix: false,
        };
        let run = match inner.supervisor.start_review(request) {
            Ok(run) => run,
            Err(error) => {
                inner.egress.end_run(&run_id);
                return Err(error.into());
            }
        };
        let cancel = run.cancel_handle();
        let wait = run.wait();
        tokio::pin!(wait);
        let answered = tokio::select! {
            answered = &mut wait => Some(answered),
            () = tokio::time::sleep(LOOK_WALL.min(inner.review_wall())) => {
                cancel.cancel();
                let _ = wait.await;
                None
            }
        };
        inner.egress.end_run(&run_id);
        match answered {
            Some(Ok(answer)) if !answer.cancelled => Ok(answer),
            Some(Ok(_)) | None => Err(CoreError::Setup("the look was stopped".to_owned())),
            Some(Err(error)) => Err(error.into()),
        }
    }

    /// Keeps `png` as a still of a print, drawn again as the camera's are; its hash.
    #[cfg(test)]
    #[allow(clippy::expect_used)]
    pub(crate) async fn camera_keep_for_tests(
        &self,
        request: &StillRequest,
        png: Vec<u8>,
    ) -> String {
        let drawn = crate::redraw::redraw(
            self.inner.modeler.jobs(),
            &crate::jobs::JobScope::default(),
            png,
            crate::attachments::SIDES,
        )
        .await
        .expect("drawn again");
        let sha256 = drawn.normal.sha256.clone();
        let kept = camera_stills::keep(&self.inner.data, request, &drawn).expect("kept");
        assert!(kept, "a new still is kept");
        sha256
    }

    /// Holds the camera's turn as a print's scheduled still does.
    #[cfg(test)]
    #[allow(clippy::expect_used)]
    pub(crate) fn camera_turn_for_tests(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.inner
            .camera_turn
            .try_lock()
            .expect("the camera is free")
    }

    /// Hands a still kept to the AI check's queue, as a check-in does after keeping it.
    #[cfg(test)]
    pub(crate) fn camera_after_kept_for_tests(&self, request: &StillRequest, sha256: &str) {
        self.camera_after_kept(request.clone(), sha256.to_owned());
    }

    /// The AI check of a still kept, as the camera's queue runs it after the still.
    #[cfg(test)]
    pub(crate) async fn camera_look_for_tests(&self, request: &StillRequest, sha256: &str) {
        Box::pin(self.camera_look(request, sha256)).await;
    }

    /// The decoder, the helper and the printer, checked before the camera is asked.
    fn camera_ready(&self) -> Result<Ready, CoreError> {
        let helper = self.camera_tools()?;
        let inputs = self.inner.lan.still_inputs().map_err(not_set_up)?;
        self.camera_connected()?;
        Ok(Ready { helper, inputs })
    }

    /// The decoder, hashed now, and the helper's path.
    fn camera_tools(&self) -> Result<PathBuf, CoreError> {
        let refused =
            |error: crate::camera::DecodeError| CoreError::NotConfigured(error.sentence());
        crate::camera::checked_decoder(&self.inner.data).map_err(refused)?;
        crate::camera::helper_path().map_err(refused)
    }

    /// Refused while the printer's status is not being read.
    fn camera_connected(&self) -> Result<(), CoreError> {
        let reading = self.inner.lan.latest();
        if !reading.is_some_and(|status| status.connected && status.ended.is_none()) {
            return Err(CoreError::NotConfigured(
                "The printer is not connected: Hotend takes a picture only while it reads the \
                 printer's status."
                    .to_owned(),
            ));
        }
        Ok(())
    }

    /// One still: taken, decoded in the sandbox and drawn again. While the watch view holds a
    /// connection the still is its next key picture; else a connection of its own takes it.
    /// The caller has the camera's turn.
    async fn camera_shot(&self, ready: Ready) -> Result<Shot, CoreError> {
        let camera = camera_of(ready.inputs, hotend_printer::lan::camera::RTSP_PORT)?;
        let held = self.inner.camera_watch.fresh(&camera.who).await;
        let (still, taken_at_ms) = match held {
            Some(taken) => (taken.picture.still.clone(), at_ms(taken.picture.arrived)),
            None => {
                let still = tokio::task::spawn_blocking(move || {
                    hotend_printer::lan::still::take_still(
                        &camera.target,
                        &camera.trust,
                        &camera.code,
                        hotend_printer::lan::still::still_limits(CONNECT_FOR),
                    )
                })
                .await
                .map_err(|error| CoreError::Setup(error.to_string()))?
                .map_err(|refusal| no_picture(&refusal.line()))?;
                (still, crate::util::now_ms())
            }
        };
        let png = crate::camera::decode_still(&self.inner.data, &ready.helper, &still.annex_b)
            .await
            .map_err(|error| CoreError::InvalidInput(error.sentence()))?;
        let drawn = crate::redraw::redraw(
            self.inner.modeler.jobs(),
            &crate::jobs::JobScope::default(),
            png,
            crate::attachments::SIDES,
        )
        .await?;
        Ok(Shot {
            drawn,
            still_bytes: still.annex_b.len(),
            slices: still.slices,
            taken_at_ms,
        })
    }

    /// The audit of one picture now ([`crate::camera_audit`]): its own line at once, or
    /// counted, with a line of how many written when its minute is up. `sha256` is asked only
    /// for a line written now.
    fn picture_audit(
        &self,
        outcome: &'static str,
        sha256: impl FnOnce() -> Option<String>,
        detail: serde_json::Value,
    ) {
        let now = std::time::Instant::now();
        let decision = self
            .inner
            .picture_audit
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .picture(outcome, now);
        match decision {
            crate::camera_audit::Decision::Now => {
                self.camera_audit("take_picture", sha256(), outcome, detail);
            }
            crate::camera_audit::Decision::Later {
                schedule: false, ..
            } => {}
            crate::camera_audit::Decision::Later { at, schedule: true } => {
                let inner = Arc::downgrade(&self.inner);
                tokio::spawn(async move {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
                    let Some(inner) = inner.upgrade() else {
                        return;
                    };
                    let core = Core { inner };
                    let count = core
                        .inner
                        .picture_audit
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .due(outcome, std::time::Instant::now().max(at));
                    if let Some(count) = count {
                        core.camera_audit(
                            "take_picture",
                            None,
                            outcome,
                            serde_json::json!({"pictures_in_a_row": count}),
                        );
                    }
                });
            }
        }
    }

    fn camera_audit(
        &self,
        name: &str,
        sha256: Option<String>,
        outcome: &str,
        detail: serde_json::Value,
    ) {
        let _ = self.inner.store.audit(NewAudit {
            project_id: None,
            run_id: None,
            kind: "camera",
            name: name.to_owned(),
            args_sha256: sha256,
            outcome: outcome.to_owned(),
            detail,
        });
    }
}
