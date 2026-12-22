//! The supervision domain's own records, and the identifiers it mints.
//!
//! What this domain persists and serves is declared here: the print
//! ([`print`]), the action an actor asks for and the record of it
//! ([`action`]), the bounded intervention an action opens ([`intervention`]),
//! the manifest a job declares ([`manifest`]), the safety envelope and the
//! decision policy takes ([`policy`]), the image stored beside an event
//! ([`image`]), and the filament ledger — a registered spool and how far its
//! figure can be trusted ([`spool`]), the commands that change one
//! ([`spool_command`]), what a print took from one ([`charge`]) and the check
//! made before a print starts ([`preflight`]) — what a start reads of the
//! operator's camera check ([`camera_check`]) — the closed vocabulary for
//! moving the printer after a print fails and what it is checked against
//! ([`recovery`]) — with the four identifiers
//! only this domain keys records by ([`ids`]), minted through the type crate's exported rule. Each is declared
//! into the schema set under `schemas/printobserver-core/` by this crate's own
//! `schemas` test, through the type crate's [`TypeContract::of`]; nothing
//! central lists them.
//!
//! [`TypeContract::of`]: printobserver_types::contract::TypeContract::of

pub mod action;
pub mod camera_check;
pub mod charge;
pub mod ids;
pub mod image;
pub mod intervention;
pub mod manifest;
pub mod policy;
pub mod preflight;
pub mod print;
pub mod recovery;
mod samples;
pub mod spool;
pub mod spool_command;

// The printer vocabulary these records carry — the state a print is in, and
// the adjustable a narrowing, an envelope's bound and an intervention name —
// re-exported beside them, so that a consumer of the records reaches what a
// record's field holds without naming the printer port itself.
pub use printobserver_printer_api::{Adjustable, PrinterState};

pub use action::{
    AcknowledgementDisposition, ActionKind, ActionRecord, ActionRequest, Actor, ActorClass,
    ExecutionOutcome, PrintAction,
};
pub use camera_check::{
    CAMERA_CHECKED_KIND, CameraCheckObjection, CameraCheckStanding, CameraCheckVerdict,
};
pub use charge::{
    ChargeKey, ChargeMethod, ChargedFilament, FilePosition, PendingCharge, PendingTaken,
    PrintOutcome, PrintSegmentKey,
};
pub use ids::{ActionId, CameraCheckId, InterventionId, SpoolId};
pub use image::ImageRecord;
pub use intervention::{Intervention, InterventionOutcome};
pub use manifest::{JobManifest, SegmentSpool};
pub use policy::{
    AgentCorrection, EffectiveBounds, PolicyDecision, RejectionReason, SafetyEnvelope, SpoolField,
    SpoolRefusalCause,
};
pub use preflight::{
    DoubtedSpool, MaterialComparison, MaterialName, MaterialObjection, MaterialResult, Preflight,
    PreflightNeed, PreflightObjection, PreflightSegment, PreflightSpool, PreflightTool,
    PreflightToolResult, PreflightVerdict, SheetComparison, SheetId, SheetObjection, SheetResult,
    ShortSpool, UnanalysedSpool, UncomparedMaterial,
};
pub use print::{ManifestNarrowing, PrintRecord};
pub use recovery::{
    ActionAllowance, AwayFromBed, BedTemperature, DEFAULT_CLEARANCE_MARGIN_MM, DEFAULT_MAX_LIFT_MM,
    LastPrint, PausedPrint, RecoveryAction, RecoveryActionKind, RecoveryConfig, RecoveryDecision,
    RecoveryField, RecoveryGrants, RecoveryPosition, RecoveryRejection, RecoveryStatus,
    RecoveryTemperatures, ToolTemperature, ZHome, ZTrust,
};
pub use spool::{
    ClearedMark, LoadedSpool, SpoolLifecycle, SpoolRecord, SpoolTrust, UnverifiedMark,
    UnverifiedMarks, UnverifiedReason, UnverifiedReasonKind,
};
pub use spool_command::SpoolCommand;
