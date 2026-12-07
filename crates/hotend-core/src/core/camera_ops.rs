//! The printer camera's operations on the core ([`crate::camera`], [`crate::camera_stills`]):
//! the decoder's state, one picture on a person's click, and the stills of a followed print,
//! taken by one queue of its own so that the printer's status link never waits on the camera.

use std::path::PathBuf;
use std::sync::{Arc, Weak};

use super::{Core, CoreError, Inner};
use crate::camera_stills::{self, PrintCameraPictures, StillRequest, StillSender};
use crate::redraw::Redrawn;
use crate::store::NewAudit;

/// How long the still client may take to connect to the camera.
const CONNECT_FOR: std::time::Duration = std::time::Duration::from_secs(3);

/// What a still needs before the camera is asked: the helper and the printer's details.
struct Ready {
    helper: PathBuf,
    inputs: crate::printer_lan::StillInputs,
}

/// A still taken and drawn again, and what the camera sent for it.
struct Shot {
    drawn: Redrawn,
    still_bytes: usize,
    slices: usize,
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
        tokio::task::spawn_blocking(move || crate::camera::CameraDecoder::of(&data))
            .await
            .map_err(|error| CoreError::Setup(error.to_string()))
    }

    /// `camera_decoder_remove`: removes the fetched decoder; audited. Fetch it again to use the
    /// camera.
    pub async fn camera_decoder_remove(&self) -> Result<crate::camera::CameraDecoder, CoreError> {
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
        Ok(status)
    }

    /// `camera_take_picture`: one still from the linked printer's camera, now: taken by the
    /// receive-only still client (`hotend_printer::lan::still`), decoded by the helper in the
    /// sandbox and drawn again by the engine like a picked picture ([`crate::camera`]). Needs
    /// the camera switched on in Settings, the decoder fetched and unchanged, and the printer
    /// linked with its status being read. The redrawn preview is returned and stored nowhere;
    /// nothing is sent anywhere. Audited by sizes.
    pub async fn camera_take_picture(&self) -> Result<crate::camera::CameraPicture, CoreError> {
        let settings = self.inner.modeler.settings()?;
        if !settings.camera.enabled {
            return Err(CoreError::NotConfigured(
                "Switch the camera on in Settings, Printer, first.".to_owned(),
            ));
        }
        let ready = self.camera_ready()?;
        let shot = Box::pin(self.camera_shot(ready)).await?;
        self.camera_audit(
            "take_picture",
            Some(shot.drawn.preview.sha256.clone()),
            "ok",
            serde_json::json!({
                "still_bytes": shot.still_bytes,
                "slices": shot.slices,
                "width": shot.drawn.normal.width,
                "height": shot.drawn.normal.height,
            }),
        );
        Ok(crate::camera::CameraPicture {
            width: shot.drawn.normal.width,
            height: shot.drawn.normal.height,
            preview_png_base64: {
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD.encode(&shot.drawn.preview.bytes)
            },
            taken_at_ms: crate::util::now_ms(),
        })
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
                let (outcome, why) = match kept {
                    Ok(Ok(_)) => ("ok", None),
                    Ok(Err(error)) => ("not_kept", Some(error.to_string())),
                    Err(error) => ("not_kept", Some(error.to_string())),
                };
                self.camera_audit(
                    "still",
                    Some(sha256),
                    outcome,
                    serde_json::json!({
                        "job": request.job_id,
                        "moment": moment,
                        "layer": request.layer,
                        "why": why,
                    }),
                );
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

    /// The decoder, the helper and the printer, checked before the camera is asked.
    fn camera_ready(&self) -> Result<Ready, CoreError> {
        let refused =
            |error: crate::camera::DecodeError| CoreError::NotConfigured(error.sentence());
        crate::camera::checked_decoder(&self.inner.data).map_err(refused)?;
        let helper = crate::camera::helper_path().map_err(refused)?;
        let inputs = self
            .inner
            .lan
            .still_inputs()
            .map_err(|sentence| CoreError::NotConfigured(sentence.to_owned()))?;
        let reading = self.inner.lan.latest();
        if !reading.is_some_and(|status| status.connected && status.ended.is_none()) {
            return Err(CoreError::NotConfigured(
                "The printer is not connected: Hotend takes a picture only while it reads the \
                 printer's status."
                    .to_owned(),
            ));
        }
        Ok(Ready { helper, inputs })
    }

    /// One still: taken, decoded in the sandbox and drawn again.
    async fn camera_shot(&self, ready: Ready) -> Result<Shot, CoreError> {
        let crate::printer_lan::StillInputs {
            ip,
            serial,
            trust,
            code,
        } = ready.inputs;
        let target = hotend_printer::lan::camera::CameraTarget::new(
            ip,
            hotend_printer::lan::camera::RTSP_PORT,
            serial,
            hotend_printer::lan::camera::Form::Rtsp,
        )
        .map_err(|_| {
            CoreError::NotConfigured(
                "The saved printer address is not on your own network.".to_owned(),
            )
        })?;
        let still = tokio::task::spawn_blocking(move || {
            hotend_printer::lan::still::take_still(
                &target,
                &trust,
                &code,
                hotend_printer::lan::still::still_limits(CONNECT_FOR),
            )
        })
        .await
        .map_err(|error| CoreError::Setup(error.to_string()))?
        .map_err(|refusal| {
            CoreError::InvalidInput(format!("The camera gave no picture: {}.", refusal.line()))
        })?;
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
        })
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
