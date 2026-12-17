//! Reading the exported files of a new version back, in the background
//! ([`crate::modeling::Modeler::read_back`]).
//!
//! Guarantees: it starts after the version is stored and shown, so it never delays one; only
//! the version a chat ends up with is read, not the ones a run or a slider passed through;
//! one read-back runs per project, and it is stopped when the person builds or sends a message,
//! so it never competes with that; when that ends, the version then current is read. When the row is there, [`CoreEvent::VersionFiles`] says so. A
//! read-back that fails says nothing about the files and shows nothing.

use std::sync::Arc;
use std::time::Duration;

use super::{Core, CoreError, Inner};
use crate::engine::CheckResult;
use crate::printing::CoreEvent;

/// How long a version must stay the current one before it is read back: a slider being
/// moved makes one version after the other.
const SETTLE: Duration = Duration::from_millis(1500);

type Waiting = std::collections::HashMap<String, tokio::task::JoinHandle<()>>;

impl Inner {
    pub(super) fn read_backs(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.read_backs.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Stops a read-back of a project that waits or runs: something the person waits for
    /// starts now.
    pub(super) fn stop_read_back(&self, project_id: &str) {
        if let Some(task) = self.read_backs().remove(project_id) {
            task.abort();
        }
    }

    /// Reads back the current version of a chat soon, when its row is not there yet. Only
    /// the long-lived cores do (`JobConfig::read_back`).
    pub(super) fn read_back_chat(&self, project_id: &str, chat_id: &str) {
        if !self.read_back {
            return;
        }
        let Ok(version) = self.modeler.current_version(project_id, chat_id) else {
            return;
        };
        let modeler = Arc::clone(&self.modeler);
        let events = self.events.clone();
        let (project, number) = (project_id.to_owned(), version.number);
        let task = tokio::spawn(async move {
            match modeler.version_detail(&project, number) {
                Ok(detail)
                    if detail.files.as_ref().is_none_or(|row| {
                        row.data["could_not_run"] == true && !row.viewer_only_failure()
                    }) => {}
                _ => return,
            }
            tokio::time::sleep(SETTLE).await;
            if modeler
                .read_back(&Core::scope(&project), &project, number)
                .await
                .is_ok()
            {
                let _ = events.send(CoreEvent::VersionFiles {
                    project_id: project,
                    version: number,
                });
            }
        });
        let mut waiting = self.read_backs();
        waiting.retain(|_, task| !task.is_finished());
        if let Some(older) = waiting.insert(project_id.to_owned(), task) {
            older.abort();
        }
    }
}

impl Core {
    /// Review and its corrections can reuse a verified STEP. Retry only
    /// missing or incomplete STEP evidence and refresh the open version.
    pub(super) async fn files_for_review(
        &self,
        project_id: &str,
        version: u32,
        cached: Option<CheckResult>,
    ) -> Result<CheckResult, CoreError> {
        if let Some(row) = cached
            && (row.data["could_not_run"] != true || row.viewer_only_failure())
        {
            return Ok(row);
        }
        let row = self.files_read_back(project_id, version).await?;
        let _ = self.inner.events.send(CoreEvent::VersionFiles {
            project_id: project_id.to_owned(),
            version,
        });
        Ok(row)
    }

    /// Reads the exported files of version `number` back now and returns the row, kept with
    /// the version from then on.
    pub async fn files_read_back(
        &self,
        project_id: &str,
        number: u32,
    ) -> Result<CheckResult, CoreError> {
        self.inner.store.version(project_id, number)?;
        Ok(self
            .inner
            .modeler
            .read_back(&Self::scope(project_id), project_id, number)
            .await?)
    }
}
