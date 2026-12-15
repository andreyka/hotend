//! Existing callers of the gateway keep their original entry points.
//! The facade and the tools use the same slicing service directly.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use super::{Gateway, ReviewSentence, SliceBackend, SliceFailure, SliceOutcome};
use crate::jobs::JobScope;
use crate::modeling::{ModelingError, VerdictRow, summary_text::PrintRows};
use crate::slicing::summary::PrintSummary;
use crate::store::PendingPrintJob;

impl Gateway {
    /// Installs one backend for both the model verdict and actual slicing.
    pub fn set_slice_backend(&self, backend: Arc<dyn SliceBackend>) {
        self.modeler.set_slice_backend(backend);
    }

    /// The injected slicer backend, if there is one.
    pub fn slice_backend_handle(&self) -> Option<Arc<dyn SliceBackend>> {
        self.modeler.slice_backend()
    }

    /// Slices a plate and records its checked output.
    pub async fn slice_current(
        &self,
        scope: &JobScope,
        project_id: &str,
        number: u32,
        profile: &str,
        plate: Option<u32>,
        test_piece: Option<&str>,
    ) -> Result<SliceOutcome, SliceFailure> {
        self.slicing
            .slice_current(scope, project_id, number, profile, plate, test_piece)
            .await
    }

    /// Reads the slice for the current layout.
    pub fn stored_slice(
        &self,
        project_id: &str,
        version: u32,
    ) -> Result<Option<SliceOutcome>, ModelingError> {
        self.slicing.stored_slice(project_id, version)
    }

    /// Queues the current slice for review.
    pub fn propose_print(
        &self,
        project_id: &str,
        number: u32,
        note: &str,
        test_piece: Option<&str>,
    ) -> Result<PendingPrintJob, SliceFailure> {
        self.slicing
            .propose_print(project_id, number, note, test_piece)
    }

    /// Checks the current plan and returns the notices for review.
    pub fn plan_state(
        &self,
        project_id: &str,
        version: u32,
        plate: u32,
        test_piece: Option<&str>,
        reading: Option<&crate::modeling::ReadingRecord>,
    ) -> Result<Option<(String, Vec<ReviewSentence>)>, ModelingError> {
        self.slicing
            .plan_state(project_id, version, plate, test_piece, reading)
    }

    /// Reads the sticking settings of a current plan.
    pub fn sticking_of(
        &self,
        project_id: &str,
        version: u32,
        plate: u32,
        test_piece: Option<&str>,
        plan_sha256: &str,
        reading: Option<&crate::modeling::ReadingRecord>,
    ) -> Result<Option<BTreeMap<String, Value>>, ModelingError> {
        self.slicing
            .sticking_of(project_id, version, plate, test_piece, plan_sha256, reading)
    }

    /// Checks whether the plan hash still matches the plate.
    pub fn plan_is_current(
        &self,
        project_id: &str,
        version: u32,
        plate: u32,
        plan_sha256: &str,
    ) -> Result<bool, ModelingError> {
        self.slicing
            .plan_is_current(project_id, version, plate, plan_sha256)
    }

    /// Composes the verdict and the current print summary.
    pub fn print_rows(
        &self,
        project_id: &str,
        version: u32,
        verdict_rows: &[VerdictRow],
    ) -> Option<PrintRows> {
        self.slicing.print_rows(project_id, version, verdict_rows)
    }

    /// Reads the print summary for the version.
    pub fn print_summary(&self, project_id: &str, version: u32) -> PrintSummary {
        self.slicing.print_summary(project_id, version)
    }
}
