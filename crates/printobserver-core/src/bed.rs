//! The bed's height, and the camera's own verdict on a check's frame.
//!
//! # The bed
//!
//! A printer that stops by itself, or is paused, parks its head and lowers its
//! bed: a Prusa CORE One drops it 50 mm, so the part stands lower and smaller
//! in the camera's frame while nothing about the camera has changed. The
//! printer says where it is in a position report — the reply to an `M114`,
//! `X:202.00 Y:-13.00 Z:69.00 E:91.75` — which the printer port reads off the
//! terminal lines already arriving ([`TerminalFact::Position`]); nothing here
//! asks the printer for one.
//!
//! The last report is kept with the job's file position the printer watch
//! next reads, and given up once the job has moved past that position by
//! more than a host's sent lines ([`PLANNED_CHANGE_REACH_BYTES`]) while not
//! paused: the printer is laying the plan again, so its bed is back at the
//! plan's height whatever an earlier report said. A print's facts state it
//! beside the plan's own height at the current file position as
//! [`BedFacts`], with how far it stands below that height once that is more
//! than [`LOWERED_OVER_MM`].
//!
//! # The camera
//!
//! What the server judged of a check's frame against the camera's landmarks
//! is stated as [`CameraView`]: the camera is in place, or it moved. It is the
//! one fact that says the camera moved; a part that looks lower or smaller
//! while the bed is lowered says nothing of the camera.
//!
//! [`TerminalFact::Position`]: printobserver_printer_api::TerminalFact::Position

use std::sync::{MutexGuard, PoisonError};

use printobserver_printer_api::{AxisPosition, JobSnapshot, PrinterState};
use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};

use crate::check_image::PlanPosition;
use crate::gcode_index::PLANNED_CHANGE_REACH_BYTES;
use crate::records::PrintRecord;
use crate::supervisor::Supervisor;

/// How far below the plan's height the bed stands, in millimetres, before it
/// counts as lowered: more than a layer's worth of a Z hop or a lift, and far
/// less than the 50 mm a parked CORE One drops it.
pub const LOWERED_OVER_MM: f64 = 5.0;

/// The bed's height as a print's supervision holds it, in millimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct BedFacts {
    /// Its height as the printer last reported it: the Z of its last position
    /// report.
    pub z_mm: f64,
    /// The plan's height at the job's current file position; absent when the
    /// plan states none there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_z_mm: Option<f64>,
    /// How far it stands below the plan's height, when that is more than
    /// 5 mm: the printer lowered it to wait, stopped or paused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowered_mm: Option<f64>,
}

impl BedFacts {
    /// The bed at `z_mm` against the plan's height there: lowered when it
    /// stands more than [`LOWERED_OVER_MM`] below it.
    #[must_use]
    pub fn at(z_mm: f64, expected_z_mm: Option<f64>) -> Self {
        let lowered_mm = expected_z_mm
            .map(|expected| ((z_mm - expected) * 100.0).round() / 100.0)
            .filter(|below| *below > LOWERED_OVER_MM);
        Self {
            z_mm,
            expected_z_mm,
            lowered_mm,
        }
    }
}

impl Sample for BedFacts {
    fn sample_full() -> Self {
        Self::at(69.0, Some(19.0))
    }

    fn sample_minimal() -> Self {
        Self::at(19.2, None)
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::at(19.2, Some(19.0))]
    }
}

/// What the server judged of a check's frame against the camera's landmarks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum CameraView {
    /// Its landmarks stand where the calibration, or the camera check the
    /// print started under, has them: the camera has not moved.
    InPlace,
    /// Its landmarks stand beyond the calibration's tolerance of where they
    /// were: the camera moved.
    Moved,
}

impl Sample for CameraView {
    fn sample_full() -> Self {
        Self::InPlace
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::Moved]
    }
}

/// The printer's last position report, while it stands.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct BedWatch(Option<PositionReport>);

/// One position report, and the file position the job stood at once it was
/// read.
#[derive(Debug, Clone, Copy)]
struct PositionReport {
    /// The bed's height it gave.
    z_mm: f64,
    /// Where the job stood at the printer watch's first read after it.
    anchor: Option<u64>,
}

impl Supervisor {
    /// What this supervisor holds of the bed, held for one read or write.
    fn bed_watch(&self) -> MutexGuard<'_, BedWatch> {
        self.bed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keep one position report the printer sent.
    pub(crate) fn note_position(&self, position: AxisPosition) {
        *self.bed_watch() = BedWatch(Some(PositionReport {
            z_mm: position.z,
            anchor: None,
        }));
    }

    /// Follow one read of a print's job against the last position report:
    /// give the report up once the job has moved on from where it stood.
    pub(crate) fn follow_bed(&self, print: &PrintRecord, job: &JobSnapshot) {
        let Some(position) = crate::planned::position_of(print, job) else {
            return;
        };
        let mut held = self.bed_watch();
        let Some(report) = held.0.as_mut() else {
            return;
        };
        let anchor = *report.anchor.get_or_insert(position);
        if job.state != PrinterState::Paused
            && position > anchor.saturating_add(PLANNED_CHANGE_REACH_BYTES)
        {
            *held = BedWatch::default();
        }
    }

    /// The bed as a print's facts state it, against the plan's height at the
    /// job's position: absent while no position report stands.
    pub(crate) fn bed_facts(&self, expected_z_mm: Option<f64>) -> Option<BedFacts> {
        self.bed_watch()
            .0
            .map(|report| BedFacts::at(report.z_mm, expected_z_mm))
    }

    /// How far below the plan's height at `plan` the bed stands, when it is
    /// lowered.
    pub(crate) fn bed_lowered_at(&self, plan: Option<&PlanPosition>) -> Option<f64> {
        let expected_z_mm = plan.and_then(|plan| {
            plan.index
                .layer_at(plan.file_position_bytes)
                .and_then(|layer| plan.index.layer_z_mm(layer))
        });
        self.bed_facts(expected_z_mm)?.lowered_mm
    }
}
