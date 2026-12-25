//! The one aggregate a caller and the agent both read.
//!
//! [`PrintContext`] is the supervision domain's own view of one print: the
//! record, the printer and job as the printer port last reported them, the
//! manifest and the bounds in force, the interventions still active, the
//! events most recently written down — the print's own, and what the printer
//! watch recorded of the machine since the print opened — the failure
//! detector's health, and what the slicer planned at the job's current file
//! position ([`crate::gcode_index`]). The loop collects it when it handles an
//! event, holds it for the turn that event prompts, and answers it to the
//! `context` operation, so what the agent reasons about is the state the event
//! was handled at rather than whatever the machine has drifted to since.
//!
//! It is declared here rather than centrally because every field of it is
//! this domain's to collect: a domain that adds a fact a turn should see edits
//! this crate and regenerates the clients, and nothing central.

use crate::bed::{BedFacts, CameraView};
use crate::chamber::{ChamberFacts, ChamberHeatCause, HeatbreakFacts};
use crate::fans::PrinterFans;
use crate::gcode_index::{
    BedArea, PlanFact, PlanMismatch, PlannedChange, PlannedChangeKind, Rise, SetValue, SlicerPlan,
};
use crate::holds::HeldSetting;
use crate::kinds::{LastResume, PrinterStop};
use crate::records::{EffectiveBounds, Intervention, JobManifest, PrintRecord};
use crate::watch::{DetectorHealth, DetectorHealthStatus};
use printobserver_printer_api::{
    HeaterSnapshot, JobError, JobSnapshot, PrinterSnapshot, PrinterState,
};
use printobserver_types::EventPayload;
use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::serde_json::Value;
use printobserver_types::{
    EventId, EventKind, EventRecord, ImageRef, PrintId, Reported, Timestamp,
};

/// Everything a supervision turn is given about one print.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrintContext {
    /// The print itself.
    pub print: PrintRecord,
    /// The printer, when a snapshot could be taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer: Option<PrinterSnapshot>,
    /// The job, when a snapshot could be taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobSnapshot>,
    /// The manifest, when the print has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<JobManifest>,
    /// The limits in force, so that the agent can see them before it asks.
    pub bounds: EffectiveBounds,
    /// The interventions still active.
    pub interventions: Vec<Intervention>,
    /// A bounded list of this print's events, newest first.
    pub recent_events: Vec<EventRecord>,
    /// The most recent image, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_image: Option<ImageRef>,
    /// The failure detector's health, and since when it has been so.
    #[serde(default)]
    pub detector: DetectorHealth,
    /// What the slicer planned at the job's current file position, read from
    /// the print's own G-code: absent when the file could not be read, or the
    /// job is not this print's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slicer: Option<SlicerPlan>,
    /// The stop the printer made by itself and waits at now, for a person at
    /// its screen; absent when none waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer_stop: Option<PrinterStop>,
    /// The chamber: what it reads, its standing target, whether the printer
    /// received that target, and how its fans run. Absent only while the
    /// printer has reported no chamber and no target stands for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chamber: Option<ChamberFacts>,
    /// The heatbreak: what it reads and its target. Absent only while the
    /// printer has reported none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heatbreak: Option<HeatbreakFacts>,
    /// The cause of every chamber or heatbreak warning standing now; empty
    /// while none stands.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heat_warnings: Vec<ChamberHeatCause>,
    /// The print's latest resume, as this server recorded it; absent when it
    /// has recorded none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_resume: Option<LastResume>,
    /// The bed's height as the printer last reported it, the plan's height at
    /// the job's position and how far below it the bed stands; absent while no
    /// position report stands ([`crate::bed`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bed: Option<BedFacts>,
    /// The settings the operator keeps for this print, which the agent may not
    /// change, each with what it stands at as far as printobserver knows. A
    /// change made on the printer's own screen may not be seen.
    #[serde(default)]
    pub held_settings: Vec<HeldSetting>,
    /// The chamber's fans as they were last reported, while that report is
    /// under 60 seconds old; absent otherwise, when how they run is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer_fans: Option<PrinterFans>,
    /// What the server judged of the check's frame against the camera's
    /// landmarks; absent when it judged none, as for a read outside a check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_view: Option<CameraView>,
}

impl Sample for PrintContext {
    fn sample_full() -> Self {
        Self {
            print: PrintRecord::sample_full(),
            printer: Some(PrinterSnapshot::sample_full()),
            job: Some(JobSnapshot::sample_full()),
            manifest: Some(JobManifest::sample_full()),
            bounds: EffectiveBounds::sample_full(),
            interventions: vec![Intervention::sample_full()],
            recent_events: vec![EventRecord::sample_full()],
            latest_image: Some(ImageRef::sample_full()),
            detector: DetectorHealth::sample_full(),
            slicer: Some(SlicerPlan::sample_full()),
            printer_stop: Some(PrinterStop::sample_full()),
            chamber: Some(ChamberFacts::sample_full()),
            heatbreak: Some(HeatbreakFacts::sample_full()),
            heat_warnings: vec![
                ChamberHeatCause::TargetNotSent,
                ChamberHeatCause::ChamberHot,
            ],
            last_resume: Some(LastResume::sample_full()),
            bed: Some(BedFacts::sample_full()),
            held_settings: vec![HeldSetting::sample_full()],
            printer_fans: Some(PrinterFans::sample_full()),
            camera_view: Some(CameraView::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            print: PrintRecord::sample_minimal(),
            printer: None,
            job: None,
            manifest: None,
            bounds: EffectiveBounds::sample_full(),
            interventions: vec![],
            recent_events: vec![],
            latest_image: None,
            detector: DetectorHealth::sample_minimal(),
            slicer: None,
            printer_stop: None,
            chamber: None,
            heatbreak: None,
            heat_warnings: Vec::new(),
            last_resume: None,
            bed: None,
            held_settings: Vec::new(),
            printer_fans: None,
            camera_view: None,
        }
    }
}

/// The payload fields a context's recent events leave out: the printer and job
/// snapshots an observation took, which the context states once as they are
/// now; the agent's own assessment and the image its turn was handed, which its
/// conversation already holds; and the bookkeeping no supervision decision
/// reads.
const UNREAD_PAYLOAD_FIELDS: [&str; 9] = [
    "printer",
    "job",
    "assessment",
    "check_image",
    "interval_s",
    "session_name",
    "harness_identity",
    "delivered",
    "waited_s",
];

/// The kinds of event a supervision turn is not shown among the print's
/// events: the server's camera and file-index bookkeeping. What each decides
/// for a check, the turn's situation states once as the image it was handed
/// and why, so read again they would only cost every turn their hashes,
/// landmarks and matrices. The operator's own reads keep every one.
///
/// The camera's four are declared by the server, which this crate does not
/// depend on; the server's own test holds this list to their kinds.
pub const UNREAD_EVENT_KINDS: [&str; 5] = [
    "camera_view_judged",
    "camera_view_refit",
    "check_image_changed",
    "first_layer_alignment_judged",
    <crate::kinds::GcodeIndexedPayload as EventPayload>::KIND,
];

/// What a supervision turn reads about one print: [`PrintContext`] with each
/// fact stated once, as it is now, and nothing no supervision decision reads.
///
/// Left out of it, each because no step of the skill, no check and no recorded
/// case decides anything by it: the print's file, provider and times; the
/// printer's and the job's own states (the print states it once); every heater's
/// offset and the time they were read (the chamber and the heatbreak are
/// stated once, beside them, as `chamber` and `heatbreak`); the printer's reported
/// feedrate, flowrate and fan (the slicer's plan states the flow and fan in
/// force, and no step reads the feedrate); the job's file, size, progress, time
/// and position (the plan states where the print is); the manifest (its limits
/// are the bounds); and the detector's health beyond its status — since when,
/// and why — which only the status read carries.
///
/// The printer and the job are stated here and nowhere in the events; each
/// event is what happened, when, and what it changed; and asked `since` an
/// event, only the events newer than it are carried, so a turn that has read
/// the rest is not handed them again. `newest_event` is what the next read
/// asks `since`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct AgentContext {
    /// The print.
    pub print: AgentPrint,
    /// The printer's heaters now, when they could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer: Option<AgentPrinter>,
    /// The error the job stopped on, when it stopped on one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_error: Option<JobError>,
    /// The limits in force, so that the agent can see them before it asks.
    pub bounds: EffectiveBounds,
    /// The interventions still active.
    pub interventions: Vec<Intervention>,
    /// What the failure detector's status is for this print: whether it is
    /// scoring the print and has flagged it, or what it is otherwise.
    pub detector: DetectorHealthStatus,
    /// This print's events newer than the one asked `since`, or its recent
    /// ones when none was named, newest first.
    pub recent_events: Vec<AgentEvent>,
    /// The most recent image, whose path is answered beside the context and
    /// whose record states its digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_image: Option<ImageRef>,
    /// The newest event of this print's, which a later read asks `since`:
    /// absent only when the print has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub newest_event: Option<EventId>,
    /// What the slicer planned at the job's current file position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slicer: Option<AgentSlicerPlan>,
    /// The stop the printer made by itself and waits at now, for a person at
    /// its screen: while it waits, nothing pauses or adjusts the print, and
    /// the print is given no scheduled check. Absent when none waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer_stop: Option<PrinterStop>,
    /// The chamber: its reading (`null` when it reported none in the last
    /// minute), its standing target (`null` when nobody set one), whether the
    /// printer received that target, and how its fans run. Absent only while
    /// the printer has reported no chamber and no target stands for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chamber: Option<ChamberFacts>,
    /// The heatbreak: its reading (`null` when it reported none in the last
    /// minute) and its target. Absent only while the printer has reported
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heatbreak: Option<HeatbreakFacts>,
    /// The cause of every chamber or heatbreak warning standing now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heat_warnings: Vec<ChamberHeatCause>,
    /// The print's latest resume: who made it, how long ago, over what, and
    /// whether its file position has advanced since. Absent when none is recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_resume: Option<LastResume>,
    /// The bed's height as the printer last reported it (`z_mm`), the plan's
    /// height at the job's position (`expected_z_mm`) and, when it stands more
    /// than 5 mm below that, how far (`lowered_mm`): a printer stopped or
    /// paused lowers it, so the part looks lower and smaller while the camera
    /// has not moved. Absent while no position report stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bed: Option<BedFacts>,
    /// The settings the operator keeps for this print, which the agent may not
    /// change, each with what it stands at as far as printobserver knows. A
    /// change made on the printer's own screen may not be seen.
    #[serde(default)]
    pub held_settings: Vec<HeldSetting>,
    /// The chamber's fans as they were last reported, while that report is
    /// under 60 seconds old; absent otherwise, when how they run is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer_fans: Option<PrinterFans>,
    /// Whether the check's frame shows the camera `in_place` or `moved`, by
    /// its landmarks: the one fact that says the camera moved. Absent when the
    /// server could not judge it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_view: Option<CameraView>,
}

/// One stop the print's own G-code plans, as a turn reads it: [`PlannedChange`]
/// numbered the way a person counts a print's changes, the first being 1.
///
/// The record a change is kept under counts from 0, as the file's own order
/// does; a turn is never handed that count, so that the number it reads and the
/// number it says are the ones the operator says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(
    crate = "printobserver_types::schemars",
    transform = crate::gcode_index::null_is_sent
)]
pub struct AgentPlannedChange {
    /// Its number among the file's changes, counting from 1 in file order.
    #[schemars(range(min = 1))]
    pub number: u32,
    /// What it stops the print for.
    pub kind: PlannedChangeKind,
    /// The byte offset of the first byte of its `M600` or `M601` line.
    pub offset_bytes: u64,
    /// The first layer printed after it, counting the first as 1: the layer
    /// whose `;Z:` is the change's height.
    pub layer: u32,
    /// That layer's height, in millimetres.
    pub z_mm: f64,
    /// The colour loaded at it, as `#RRGGBB` in upper case; null for an
    /// `M601`, and for an `M600` whose file names no colour.
    pub color: Option<String>,
}

impl From<&PlannedChange> for AgentPlannedChange {
    fn from(change: &PlannedChange) -> Self {
        Self {
            number: change.index.saturating_add(1),
            kind: change.kind,
            offset_bytes: change.offset_bytes,
            layer: change.layer,
            z_mm: change.z_mm,
            color: change.color.clone(),
        }
    }
}

/// What the slicer planned at the job's current file position, as a turn reads
/// it: [`SlicerPlan`] with each planned change an [`AgentPlannedChange`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct AgentSlicerPlan {
    /// The colour the print should be laying at the current position, as
    /// `#RRGGBB`; absent when the file plans no change or names no colour
    /// there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_color: Option<String>,
    /// The next change the file plans after the current position; absent when
    /// it plans none there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_change: Option<AgentPlannedChange>,
    /// The slicer's own count of the minutes to that change, from the latest
    /// `M73 C` the position has reached; absent when there is no next change
    /// or no count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes_to_next_change: Option<i64>,
    /// The planned change the printer is waiting at now, for a person to
    /// finish; absent when it is waiting at none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_waiting: Option<AgentPlannedChange>,
    /// The layer the print is in, counting the first as 1; absent before the
    /// first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<usize>,
    /// The current layer's height, in millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_mm: Option<f64>,
    /// The final layer's height, in millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_z_mm: Option<f64>,
    /// What the current layer lays material as, in the order the file first
    /// names each: `Perimeter`, `Support material`, `Bridge infill`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// The slicer's own estimate of the minutes left, at the current position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes_left: Option<i64>,
    /// The flow factor, one meaning one hundred percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_factor: Option<SetValue>,
    /// The part-cooling fan speed, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_percent: Option<SetValue>,
    /// How many objects the file lays down; absent when it labels none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_count: Option<usize>,
    /// The bed area each object the file lays down covers, unnamed, as
    /// `[x_min, y_min, x_max, y_max]` in whole millimetres, in the order of
    /// the file's object numbers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<BedArea>,
    /// How far the plan has risen since an earlier frame; absent before any
    /// frame is half an hour old.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rise: Option<Rise>,
    /// Each setting in force the plan at this height says is wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at_odds: Vec<PlanMismatch>,
    /// The facts the file does not state, which are therefore unknown rather
    /// than absent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<PlanFact>,
}

impl From<&SlicerPlan> for AgentSlicerPlan {
    fn from(plan: &SlicerPlan) -> Self {
        Self {
            expected_color: plan.expected_color.clone(),
            next_change: plan.next_change.as_ref().map(AgentPlannedChange::from),
            minutes_to_next_change: plan.minutes_to_next_change,
            change_waiting: plan.change_waiting.as_ref().map(AgentPlannedChange::from),
            layer: plan.layer,
            z_mm: plan.z_mm,
            final_z_mm: plan.final_z_mm,
            types: plan.types.clone(),
            minutes_left: plan.minutes_left,
            flow_factor: plan.flow_factor.clone(),
            fan_percent: plan.fan_percent.clone(),
            object_count: plan.object_count,
            objects: plan.objects.clone(),
            rise: plan.rise.clone(),
            at_odds: plan.at_odds.clone(),
            unknown: plan.unknown.clone(),
        }
    }
}

/// The print a context is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct AgentPrint {
    /// Its identifier.
    pub id: PrintId,
    /// What the printer was last found doing with it, or the state it ended in.
    pub state: PrinterState,
    /// Why it ended, once it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<String>,
}

/// The printer's heaters as they are now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct AgentPrinter {
    /// Each tool's heater, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<AgentHeater>,
    /// The bed's heater, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bed: Option<AgentHeater>,
}

/// One heater, in degrees Celsius: each reading absent when the printer did not
/// report it, or reported one outside what a heater can read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct AgentHeater {
    /// The temperature it is at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_c: Option<f64>,
    /// The temperature it is driving towards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_c: Option<f64>,
}

/// One event of the print's, as a turn reads it: what happened, when, and the
/// facts it changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct AgentEvent {
    /// Its identifier, which a later read asks `since`.
    pub id: EventId,
    /// What kind of event it is.
    pub kind: EventKind,
    /// When it was received.
    pub received_at: Timestamp,
    /// What it carried, less the snapshots the context states once, the
    /// agent's own assessment and the bookkeeping no decision reads.
    #[serde(default, skip_serializing_if = "is_empty_payload")]
    pub payload: Value,
}

/// Whether a payload says nothing.
fn is_empty_payload(payload: &Value) -> bool {
    match payload {
        Value::Null => true,
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    }
}

/// The events a context read asked `since` one carries: that event, and the
/// print's events newer than it, newest first.
#[derive(Debug, Clone, Copy)]
pub struct Since<'events> {
    /// The event named.
    pub event: EventId,
    /// Every event of the print's newer than it, newest first.
    pub newer: &'events [EventRecord],
}

impl PrintContext {
    /// What a supervision turn reads of this context: its recent events, or
    /// those `since` names when it names any.
    #[must_use]
    pub fn for_agent(&self, since: Option<Since<'_>>) -> AgentContext {
        let heater = |heater: &HeaterSnapshot| AgentHeater {
            actual_c: in_range(heater.actual_c.as_ref()),
            target_c: in_range(heater.target_c.as_ref()),
        };
        let (events, newest_event) = match since {
            Some(since) => (
                since.newer,
                Some(since.newer.first().map_or(since.event, |newest| newest.id)),
            ),
            None => (
                self.recent_events.as_slice(),
                self.recent_events.first().map(|newest| newest.id),
            ),
        };
        AgentContext {
            print: AgentPrint {
                id: self.print.id,
                state: self.print.state.clone(),
                end_reason: self.print.end_reason.clone(),
            },
            printer: self.printer.as_ref().map(|printer| AgentPrinter {
                tools: printer.tools.iter().map(heater).collect(),
                bed: printer.bed.as_ref().map(heater),
            }),
            job_error: self.job.as_ref().and_then(|job| job.error.clone()),
            bounds: self.bounds.clone(),
            interventions: self.interventions.clone(),
            detector: self.detector.status(),
            recent_events: events
                .iter()
                .filter(|event| !UNREAD_EVENT_KINDS.contains(&event.kind().as_str()))
                .map(agent_event)
                .collect(),
            latest_image: self.latest_image.clone(),
            newest_event,
            slicer: self.slicer.as_ref().map(AgentSlicerPlan::from),
            printer_stop: self.printer_stop.clone(),
            chamber: self.chamber.clone(),
            heatbreak: self.heatbreak.clone(),
            heat_warnings: self.heat_warnings.clone(),
            last_resume: self.last_resume.clone(),
            bed: self.bed.clone(),
            held_settings: self.held_settings.clone(),
            printer_fans: self.printer_fans,
            camera_view: self.camera_view,
        }
    }
}

/// The facts a supervision turn is handed up front: the context read as the
/// turn began, as [`AgentContext`] answers it — and no field that answer does
/// not carry — with its events cut to [`unseen_events`]: what happened that the
/// agent has not been shown, which its own conversation does not hold.
///
/// What the turn is handed beside its facts is not stated in them again: its
/// own event, `shown`, which it is handed whole, is left out of the events, and
/// out of `newest_event` when it is the newest; and `latest_image` is left out,
/// the turn being handed its image and none of its commands reading that
/// record.
///
/// The settings the operator keeps and the fans' reading are each stated in one
/// short sentence, under the same name, rather than as a document. So is how far
/// the plan has risen: read as a bare pair of numbers, the height it rose from
/// was once taken for the rise, and a healthy print paused for not having grown
/// that far. The frame it rose from is named by its height, not by an instant,
/// which found its way into what a person reads. What the
/// plan's own facts already say is left out: how many objects it lists, and the
/// bed's expected height where that is the layer's.
#[must_use]
pub fn turn_facts(
    context: &AgentContext,
    shown: EventId,
) -> Option<printobserver_types::serde_json::Map<String, Value>> {
    let mut facts = context.clone();
    facts.recent_events = unseen_events(&context.recent_events);
    facts.recent_events.retain(|event| event.id != shown);
    facts.newest_event = facts.newest_event.filter(|newest| *newest != shown);
    facts.latest_image = None;
    let held: Vec<String> = facts
        .held_settings
        .iter()
        .map(HeldSetting::to_string)
        .collect();
    let fans = facts.printer_fans.as_ref().map(PrinterFans::in_short);
    let rise = facts
        .slicer
        .as_ref()
        .and_then(|plan| plan.rise.as_ref())
        .map(Rise::in_short);
    let unread_over_target = fans.is_none() && facts.chamber.as_ref().is_some_and(over_target);
    match printobserver_types::serde_json::to_value(facts) {
        Ok(Value::Object(mut fields)) => {
            if held.is_empty() {
                fields.remove("held_settings");
            } else {
                fields.insert("held_settings".to_owned(), Value::from(held.join(", ")));
            }
            if let Some(fans) = fans {
                fields.insert("printer_fans".to_owned(), Value::from(fans));
            }
            if unread_over_target
                && let Some(chamber) = fields.get_mut("chamber").and_then(Value::as_object_mut)
            {
                chamber.insert("fan_speed".to_owned(), Value::from(FAN_SPEED_UNKNOWN));
            }
            if let Some(rise) = rise
                && let Some(plan) = fields.get_mut("slicer").and_then(Value::as_object_mut)
            {
                plan.insert("rise".to_owned(), Value::from(rise));
            }
            without_repeats(&mut fields);
            Some(fields)
        }
        _ => None,
    }
}

/// What a turn's facts say of the speed of the fans of a chamber over its
/// target while no fresh report of them stands. Said, because an agent left to
/// notice that a reading is missing answered as if it had one, or said a speed
/// it was given was unknown.
const FAN_SPEED_UNKNOWN: &str = "not known now";

/// Whether a chamber reads over its standing target.
fn over_target(chamber: &ChamberFacts) -> bool {
    matches!((chamber.actual_c, chamber.target_c), (Some(actual), Some(target)) if actual > target)
}

/// Drop from a turn's facts each value another of them already states: the
/// count of the objects the plan lists, and the bed's expected height where it
/// is the layer's own. One that differs stays.
fn without_repeats(facts: &mut printobserver_types::serde_json::Map<String, Value>) {
    let plan = facts.get("slicer");
    let layer_z_mm = plan.and_then(|plan| plan.get("z_mm")).cloned();
    let listed = plan
        .and_then(|plan| plan.get("objects"))
        .and_then(Value::as_array)
        .map(|objects| Value::from(objects.len()));
    for (holder, repeat, stated) in [
        ("bed", "expected_z_mm", layer_z_mm),
        ("slicer", "object_count", listed),
    ] {
        if let Some(fields) = facts.get_mut(holder).and_then(Value::as_object_mut)
            && stated.is_some()
            && fields.get(repeat) == stated.as_ref()
        {
            fields.remove(repeat);
        }
    }
}

/// Of a print's events, newest first, those the agent has not been shown:
/// every event newer than its last answer, and every one that arrived while
/// the turn behind that answer ran — after the event that turn answered, which
/// its acknowledgement names — and was not that turn's own doing: a person's
/// resume taken as the agent answered, or the printer's own report. The turn's
/// own requests, their outcomes and what it recorded of itself are left out, and
/// so is the acknowledgement written from that answer after the turn ended, with
/// its outcome: the conversation already holds the answer it was written from. A
/// print the agent has not answered on keeps every event; one whose answered
/// event cannot be found keeps every event back to the answer before, its
/// own aside, because one shown twice costs less than one never shown.
#[must_use]
pub fn unseen_events(events: &[AgentEvent]) -> Vec<AgentEvent> {
    let is_answer = |event: &AgentEvent| {
        event.kind.as_str() == <crate::kinds::AgentAssessmentPayload as EventPayload>::KIND
    };
    let Some(answered) = events.iter().position(is_answer) else {
        return events.to_vec();
    };
    let (newer, older) = events.split_at(answered);
    let older = &older[1..];
    let turn = &older[..older.iter().position(is_answer).unwrap_or(older.len())];
    let during = events
        .iter()
        .find_map(agents_acknowledged_event)
        .and_then(|answered_event| turn.iter().position(|event| event.id == answered_event))
        .map_or(turn, |at| &turn[..at]);
    let own: Vec<&Value> = during
        .iter()
        .filter(|event| is_agents_request(event))
        .filter_map(|event| event.payload.get("action_id"))
        .collect();
    let acknowledged: Vec<&Value> = newer
        .iter()
        .filter(|event| agents_acknowledged_event(event).is_some())
        .filter_map(|event| event.payload.get("action_id"))
        .collect();
    let mut unseen: Vec<AgentEvent> = newer
        .iter()
        .filter(|event| {
            !event
                .payload
                .get("action_id")
                .is_some_and(|action| acknowledged.contains(&action))
        })
        .cloned()
        .collect();
    unseen.extend(
        during
            .iter()
            .filter(|event| {
                !TURNS_OWN_KINDS.contains(&event.kind.as_str())
                    && !event
                        .payload
                        .get("action_id")
                        .is_some_and(|action| own.contains(&action))
            })
            .cloned(),
    );
    unseen
}

/// What a turn records of itself as it runs: the looks it took and the session
/// it opened, which it already saw or has no use for.
const TURNS_OWN_KINDS: [&str; 2] = [
    <crate::kinds::CameraLookPayload as EventPayload>::KIND,
    <printobserver_supervisor_api::SupervisionSessionOpenedPayload as EventPayload>::KIND,
];

/// Whether an event is a request the agent made.
fn is_agents_request(event: &AgentEvent) -> bool {
    event.kind.as_str() == <crate::kinds::ActionRequestedPayload as EventPayload>::KIND
        && event
            .payload
            .get("actor")
            .is_some_and(|actor| actor.get("agent").is_some())
}

/// The event an acknowledgement the agent asked for names, when this is one.
fn agents_acknowledged_event(event: &AgentEvent) -> Option<EventId> {
    if !is_agents_request(event) {
        return None;
    }
    let action = event.payload.get("action")?;
    if action.get("action")?.as_str()? != "acknowledge_failure" {
        return None;
    }
    printobserver_types::serde_json::from_value(action.get("event_id")?.clone()).ok()
}

/// The events newer than `since`, newest first, when `events` — newest first —
/// holds it.
#[must_use]
pub fn newer_than(events: &[EventRecord], since: EventId) -> Option<&[EventRecord]> {
    events
        .iter()
        .position(|event| event.id == since)
        .map(|at| &events[..at])
}

/// A reading in range, as its value alone.
fn in_range(reported: Option<&Reported<f64>>) -> Option<f64> {
    reported
        .filter(|reported| !reported.out_of_range())
        .map(Reported::value)
}

/// One event, as a turn reads it.
fn agent_event(event: &EventRecord) -> AgentEvent {
    let mut payload = event.body.payload.clone();
    if let Value::Object(fields) = &mut payload {
        for unread in UNREAD_PAYLOAD_FIELDS {
            fields.remove(unread);
        }
    }
    number_planned_changes(&mut payload);
    AgentEvent {
        id: event.id,
        kind: event.kind().clone(),
        received_at: event.received_at,
        payload,
    }
}

/// One event as a turn is shown it, whether as its trigger or among those that
/// arrived while another turn ran: the event itself, each planned change its
/// payload names numbered from 1 ([`number_planned_changes`]).
#[must_use]
pub(crate) fn as_a_turn_reads(event: &EventRecord) -> EventRecord {
    let mut shown = event.clone();
    number_planned_changes(&mut shown.body.payload);
    shown
}

/// The count-from-0 fields a payload may name a planned change by, each with
/// the count-from-1 field a turn reads in its place.
const PLANNED_CHANGE_INDICES: [(&str, &str); 2] = [
    ("change_index", "change_number"),
    ("planned_change", "planned_change_number"),
];

/// Number every planned change a payload names from 1, as a turn reads one.
///
/// A [`PlannedChange`] a payload carries — the change a print reached or
/// carried on from — is written as an [`AgentPlannedChange`]; a refusal's
/// `change_index` and a filament change signal's `planned_change` are written
/// as `change_number` and `planned_change_number`, one more. Nothing else is
/// touched, so a turn is never handed a planned change counted from 0.
fn number_planned_changes(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (index, number) in PLANNED_CHANGE_INDICES {
                if let Some(counted) = fields.get(index).and_then(Value::as_u64) {
                    fields.remove(index);
                    fields.insert(number.to_owned(), Value::from(counted.saturating_add(1)));
                }
            }
            if let Some(change) = fields.get_mut("change") {
                let numbered =
                    printobserver_types::serde_json::from_value::<PlannedChange>(change.clone())
                        .ok()
                        .and_then(|planned| {
                            printobserver_types::serde_json::to_value(AgentPlannedChange::from(
                                &planned,
                            ))
                            .ok()
                        });
                if let Some(numbered) = numbered {
                    *change = numbered;
                }
            }
            fields.values_mut().for_each(number_planned_changes);
        }
        Value::Array(items) => items.iter_mut().for_each(number_planned_changes),
        _ => {}
    }
}

impl Sample for AgentContext {
    fn sample_full() -> Self {
        PrintContext::sample_full().for_agent(None)
    }

    fn sample_minimal() -> Self {
        PrintContext::sample_minimal().for_agent(None)
    }
}
