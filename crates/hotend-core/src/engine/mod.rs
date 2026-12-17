//! The engine worker's contract as Rust types (PROTOCOL.md section 3).
//!
//! [`EngineRequest`] is what the core writes to `request.json`; [`EngineResult`] is what it
//! accepts from `result.json`. The result is hostile input: parsing is strict (unknown fields
//! are rejected) and [`EngineResult::sanitize`] bounds every name, string and count before
//! anything else in the core looks at it.

mod assessment;
mod request;
mod result;
#[cfg(test)]
pub(crate) use result::MAX_CLEARANCE_MM;
pub(crate) use result::MAX_PARTS;

pub use request::{
    Anchor, BuildOrient, BuildRequest, CalibrateRequest, CardRef, CheckOptions, CheckOrientation,
    DocsRequest, EngineContext, EngineLimits, EngineRequest, ExportFormat, ExportRequest,
    FeatureChange, FeaturesRequest, GaugeFeature, GaugeReading, GaugeRequest, Keepout,
    MAX_KEEPOUTS, MAX_SWEEP_SETTINGS, MaterialContext, MeasureRequest, NozzleContext, Outputs,
    PlanRequest, PrepareRequest, PrepareStage, PrinterContext, Reach, ReadBackRequest,
    SavedParameter, Section, SectionPlane, SweepRequest, THUMBNAIL_NAMES, UpHint, VIEW_NAMES,
    ViewsRequest,
};
pub use result::{
    Artifacts, BBox, CalibrationChange, CheckResult, CheckSeverity, CheckStatus, ComponentUse,
    DocEntry, EngineError, EngineResult, EngineStatus, FeatureIndex, FeatureItem, Gauge,
    GaugeClearance, GaugeDimension, InvalidResult, Orientation, ParamSpec, PartSummary, Plate,
    PlateItem, PlateLayout, Question, SweepFailure, SweepReport, SweepRequirement, SweepSample,
    TEST_PIECE_LABEL_CHARS, TestPiece, USE_FAMILIES, USE_KINDS, USE_NEEDS, USE_STATES,
    USE_TEXT_CHARS, USE_WAYS, Unplaced, UseBrief, UseMaterial, UseNeed,
};
pub use result::{
    CAVEAT_ANSWERS, CHARACTERISTIC_STATES, PROOF_KINDS, USE_ASPECTS, UseCaveat, UseCharacteristic,
    UseProof,
};

pub use request::PictureRequest;
pub use result::{PICTURE_FORMATS, PICTURE_REFUSALS, PICTURE_SUBSAMPLINGS, PictureOut};

/// The protocol version this build speaks.
pub const PROTOCOL_VERSION: u32 = 0;
