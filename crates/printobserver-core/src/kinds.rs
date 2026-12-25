//! The event kinds and source names the supervision domain writes.
//!
//! Each kind here is one the supervision loop, the action chokepoint or the
//! expiry sweep raises itself, declared under a [`KIND`](EventPayload::KIND)
//! of its own and written down through the envelope
//! [`printobserver_types::event`] declares. Nothing outside this crate names
//! these kinds to write them; a reader elsewhere reads one back through
//! [`EventRecord::payload_as`](printobserver_types::EventRecord::payload_as)
//! and is answered nothing for a record of another kind.
//!
//! The three source names are the actors this domain writes events on behalf
//! of: the supervisor itself, a person, and the supervising agent.
//!
//! The printer timeline — every print's start and end, every charge against a
//! spool, every change to the spool ledger, and every change the printer watch
//! finds in the machine itself, and every recovery asked of it — is the
//! twenty-five kinds [`TIMELINE_KINDS`] lists.
//! A spool event is written with no print unless it happened during one, in
//! which case it carries that print's; the four the printer watch writes are
//! the printer's rather than any print's, and are written with no print at
//! all, naming in their payload the print they happened during or after. The
//! three a recovery writes are the printer's too, and are written with no
//! print.

use crate::gcode_index::PlannedChange;
use crate::records::{
    AcknowledgementDisposition, ActionId, Actor, CAMERA_CHECKED_KIND, CameraCheckId, ChargeKey,
    ChargeMethod, ChargedFilament, ClearedMark, FilePosition, InterventionId, InterventionOutcome,
    LoadedSpool, PendingCharge, PendingTaken, PolicyDecision, Preflight, PrintAction, PrintOutcome,
    RecoveryAction, RecoveryRejection, SpoolCommand, SpoolId, SpoolRecord, UnverifiedReason,
};
use printobserver_printer_api::{Adjustable, JobSnapshot, PrinterSnapshot, PrinterState};
use printobserver_supervisor_api::{AgentAssessment, ImageFallback, ImageKind};
use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::{
    EventId, EventKind, EventPayload, EventSource, FileName, PrintId, Timestamp,
};

/// The source name of an event the supervisor raised itself.
pub const SYSTEM_SOURCE: &str = "system";

/// The source name of an event a person raised.
pub const OPERATOR_SOURCE: &str = "operator";

/// The source name of an event the supervising agent raised.
pub const AGENT_SOURCE: &str = "agent";

/// The source of an event the supervisor raised itself.
#[must_use]
pub fn system_source() -> EventSource {
    EventSource::new(SYSTEM_SOURCE)
}

/// The source of an event a person raised.
#[must_use]
pub fn operator_source() -> EventSource {
    EventSource::new(OPERATOR_SOURCE)
}

/// The source of an event the supervising agent raised.
#[must_use]
pub fn agent_source() -> EventSource {
    EventSource::new(AGENT_SOURCE)
}

/// An actor asked for an action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct ActionRequestedPayload {
    /// The action's identifier.
    pub action_id: ActionId,
    /// What was asked for.
    pub action: PrintAction,
    /// Who asked.
    pub actor: Actor,
}

impl EventPayload for ActionRequestedPayload {
    const KIND: &'static str = "action_requested";
}

impl Sample for ActionRequestedPayload {
    fn sample_full() -> Self {
        Self {
            action_id: ActionId::sample_full(),
            action: PrintAction::sample_full(),
            actor: Actor::sample_full(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            action: PrintAction::sample_minimal(),
            ..Self::sample_full()
        }
    }
}

/// An accepted action reached the printer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct ActionExecutedPayload {
    /// The action's identifier.
    pub action_id: ActionId,
    /// The bounded intervention it opened, when it opened one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intervention_id: Option<InterventionId>,
    /// How far into its file the print had last been read to have got when
    /// the action was taken, in bytes, when that was known: what places a
    /// change against the commands the file sets the same thing with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_position_bytes: Option<i64>,
}

impl EventPayload for ActionExecutedPayload {
    const KIND: &'static str = "action_executed";
}

impl Sample for ActionExecutedPayload {
    fn sample_full() -> Self {
        Self {
            action_id: ActionId::sample_full(),
            intervention_id: Some(InterventionId::sample_full()),
            file_position_bytes: Some(4_096),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            action_id: ActionId::sample_full(),
            intervention_id: None,
            file_position_bytes: None,
        }
    }
}

/// Policy refused an action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct ActionRejectedPayload {
    /// The action's identifier.
    pub action_id: ActionId,
    /// The whole decision, carrying which rejection it was.
    pub decision: PolicyDecision,
}

impl EventPayload for ActionRejectedPayload {
    const KIND: &'static str = "action_rejected";
}

impl Sample for ActionRejectedPayload {
    fn sample_full() -> Self {
        Self {
            action_id: ActionId::sample_full(),
            decision: PolicyDecision::sample_full(),
        }
    }
}

/// A bounded intervention expired.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct InterventionExpiredPayload {
    /// The intervention's identifier.
    pub intervention_id: InterventionId,
    /// What it had changed.
    pub adjustable: Adjustable,
    /// What became of it.
    pub outcome: InterventionOutcome,
}

impl EventPayload for InterventionExpiredPayload {
    const KIND: &'static str = "intervention_expired";
}

impl Sample for InterventionExpiredPayload {
    fn sample_full() -> Self {
        Self {
            intervention_id: InterventionId::sample_full(),
            adjustable: Adjustable::Feedrate,
            outcome: InterventionOutcome::Restored,
        }
    }
}

/// The agent wrote down what it made of a turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct AgentAssessmentPayload {
    /// The session the turn ran in.
    pub session_name: String,
    /// What the agent answered with.
    pub assessment: AgentAssessment,
    /// The image the turn was handed, and the event it was the check of;
    /// absent when the turn was handed none.
    ///
    /// Every check image is a file of its own, never written over by a
    /// later check, so this names the exact bytes this turn judged however
    /// many turns ran after it. A turn reads it nowhere: its own
    /// conversation holds the image it was handed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_image: Option<TurnCheckImage>,
}

impl EventPayload for AgentAssessmentPayload {
    const KIND: &'static str = "agent_assessment";
}

impl Sample for AgentAssessmentPayload {
    fn sample_full() -> Self {
        Self {
            session_name: "print-0191f0a0".to_owned(),
            assessment: AgentAssessment::sample_full(),
            check_image: Some(TurnCheckImage::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            session_name: "print-0191f0a0".to_owned(),
            assessment: AgentAssessment::sample_full(),
            check_image: None,
        }
    }
}

/// The image one supervision turn was handed: where it is, which event it was
/// the check of, and what the turn was told about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct TurnCheckImage {
    /// The event the turn was about — the observation or alert whose check
    /// this image is.
    pub event_id: EventId,
    /// Where the image's bytes are, absolute on the supervisor's own host.
    pub path: std::path::PathBuf,
    /// The line the turn was told what the image is in; absent when what
    /// made it said nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Which image it is; absent when what made it did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ImageKind>,
    /// Why it is the whole frame; absent for the three-panel image, or when
    /// what made it gave no reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<ImageFallback>,
    /// When the frame it shows was captured, when the turn was told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_captured_at: Option<Timestamp>,
}

impl Sample for TurnCheckImage {
    fn sample_full() -> Self {
        Self {
            event_id: EventId::sample_full(),
            path: std::path::PathBuf::from(
                "/var/lib/printobserver/check-images/frame-composite-after-first.jpg",
            ),
            note: Some(
                "the whole camera frame, scaled to fit 1280x720 and uncropped: the printer \
                 reports the print paused"
                    .to_owned(),
            ),
            kind: Some(ImageKind::WholeFrame),
            fallback: Some(ImageFallback::sample_minimal()),
            frame_captured_at: Some(Timestamp::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            event_id: EventId::sample_full(),
            path: std::path::PathBuf::from("/var/lib/printobserver/images/frame.jpg"),
            note: None,
            kind: None,
            fallback: None,
            frame_captured_at: None,
        }
    }
}

/// The agent answered that a running print should stop, and asked for no
/// pause or cancel — not even when asked again — so nothing stopped it.
///
/// An answer records a judgement and does not act: acting is a request that
/// policy rules on. Written to the print's history, where a refused pause is,
/// so the person reading it is told the print the agent judged should stop is
/// still running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct AgentStopUnactedPayload {
    /// The event the turn was about.
    pub event_id: EventId,
    /// The session the turn ran in.
    pub session_name: String,
    /// What the agent said it saw, as its answer's summary put it.
    pub summary: String,
}

impl EventPayload for AgentStopUnactedPayload {
    const KIND: &'static str = "agent_stop_unacted";
}

impl Sample for AgentStopUnactedPayload {
    fn sample_full() -> Self {
        Self {
            event_id: EventId::sample_full(),
            session_name: "print-0191f0a0".to_owned(),
            summary: "The part has moved off its planned place.".to_owned(),
        }
    }
}

/// An operator acknowledged an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct OperatorAcknowledgementPayload {
    /// The event being acknowledged.
    pub acknowledged_event_id: EventId,
    /// What the operator asked for next.
    pub disposition: AcknowledgementDisposition,
}

impl EventPayload for OperatorAcknowledgementPayload {
    const KIND: &'static str = "operator_acknowledgement";
}

impl Sample for OperatorAcknowledgementPayload {
    fn sample_full() -> Self {
        Self {
            acknowledged_event_id: EventId::sample_full(),
            disposition: AcknowledgementDisposition::Watch,
        }
    }
}

/// Somebody took a fresh look at the print, or at the printer when no print
/// was named.
///
/// Written down once the camera has been asked for its frame, together with
/// that frame as this event's image, so that nobody reading the look finds it
/// without the frame it was taken with. A frame the camera would not give is
/// recorded against the look as a port failure. A look at the printer belongs
/// to no print, waits on nothing that arrives for one, and so delivers
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct CameraLookPayload {
    /// How long the look waited for something to happen before it was taken,
    /// in whole seconds.
    pub waited_s: u32,
    /// The events for the print that arrived while it waited, and that it
    /// handed to whoever looked, oldest first.
    #[serde(default)]
    pub delivered: Vec<EventId>,
    /// When the frame this look answered was captured, which its source says or
    /// the moment it answered; absent when there is no frame. Two looks naming one
    /// instant saw one frame: no newer one had been taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_captured_at: Option<Timestamp>,
}

impl EventPayload for CameraLookPayload {
    const KIND: &'static str = "camera_look";
}

impl Sample for CameraLookPayload {
    fn sample_full() -> Self {
        Self {
            waited_s: 60,
            delivered: vec![EventId::sample_full()],
            frame_captured_at: Some(Timestamp::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            waited_s: 0,
            delivered: Vec::new(),
            frame_captured_at: None,
        }
    }
}

/// The supervisor looked in on an active print on its own schedule, with no
/// detector having said anything about it.
///
/// What a failure detector never alerts on — a progress that stopped moving, a
/// heater whose target fell to nothing mid-print, a fan cut at a bridge, a wall
/// going thin — is still on the machine and in the camera's frame, so every
/// active print is given one of these each interval and a turn on it. It
/// carries what the printer reported as it was taken; the frame the camera gave
/// at the same moment, untagged by any detector, is this event's image.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PeriodicObservationPayload {
    /// How often these are taken, in whole seconds.
    pub interval_s: u64,
    /// The printer's state as the observation was taken, absent when it could
    /// not be read — which the history records as a port failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printer: Option<PrinterSnapshot>,
    /// The job the printer reported as the observation was taken, absent when
    /// it could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobSnapshot>,
    /// When the observation's frame was captured, which its source says or the
    /// moment it answered; absent when there is no frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_captured_at: Option<Timestamp>,
}

impl EventPayload for PeriodicObservationPayload {
    const KIND: &'static str = "periodic_observation";
}

impl Sample for PeriodicObservationPayload {
    fn sample_full() -> Self {
        Self {
            interval_s: 120,
            printer: Some(PrinterSnapshot::sample_full()),
            job: Some(JobSnapshot::sample_full()),
            frame_captured_at: Some(Timestamp::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            interval_s: 120,
            printer: None,
            job: None,
            frame_captured_at: None,
        }
    }
}

/// The camera answered a request for a frame with a server error, and is being
/// asked again.
///
/// A camera server that could not take a frame this time — go2rtc answers
/// `500` with `exit status 69` — is often one that will take the next, so a
/// fetch answered `500` to `599` is made again after a short wait, a bounded
/// number of times. One of these is written down for each such answer, as it
/// happens, before the wait; a fetch whose every attempt was refused is
/// recorded as a port failure only once the attempts run out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct CameraRetryPayload {
    /// Which attempt the camera refused, counting from one.
    pub attempt: u32,
    /// How many attempts the fetch may make in all.
    pub attempts: u32,
    /// The HTTP status the camera answered.
    pub status: u16,
    /// The start of what the camera answered with, as text.
    pub excerpt: String,
    /// How long the fetch waits before its next attempt, in milliseconds.
    pub backoff_ms: u64,
}

impl EventPayload for CameraRetryPayload {
    const KIND: &'static str = "camera_retry";
}

impl Sample for CameraRetryPayload {
    fn sample_full() -> Self {
        Self {
            attempt: 1,
            attempts: 4,
            status: 500,
            excerpt: "exit status 69".to_owned(),
            backoff_ms: 500,
        }
    }

    fn sample_minimal() -> Self {
        Self {
            excerpt: String::new(),
            ..Self::sample_full()
        }
    }
}

/// Why a camera frame was not one to hand the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum FrameCause {
    /// It decoded, but is near-uniform grey: its grey-level spread is below
    /// the configured blank-frame bound.
    Blank,
    /// It is not a whole image: a strict decode refused it.
    Undecodable,
}

impl Sample for FrameCause {
    fn sample_full() -> Self {
        Self::Blank
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::Undecodable]
    }
}

/// The camera gave no usable frame for a look or a periodic observation,
/// however many times it was asked.
///
/// Written in place of the look or the observation it was for, so that no
/// frame the camera could not give is handed to the agent as one it did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct CameraDegradedPayload {
    /// How many frames were fetched, every one of them bad.
    pub attempts: u32,
    /// Why the last of them was bad.
    pub cause: FrameCause,
    /// What was wrong with each, in words.
    pub detail: String,
}

impl EventPayload for CameraDegradedPayload {
    const KIND: &'static str = "camera_degraded";
}

impl Sample for CameraDegradedPayload {
    fn sample_full() -> Self {
        Self {
            attempts: 3,
            cause: FrameCause::Blank,
            detail: "every frame was near-uniform grey (grey-level spread 2.1 below 36.5)"
                .to_owned(),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            cause: FrameCause::Undecodable,
            detail: "every frame failed a strict decode: the image ends early".to_owned(),
            ..Self::sample_full()
        }]
    }
}

/// A print's G-code was read and indexed: what the slicer planned at each
/// file position is now known for it, without reading the file again.
///
/// Written once per index built, which is once per print for as long as the
/// server runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct GcodeIndexedPayload {
    /// The file that was indexed.
    pub file_name: FileName,
    /// How many bytes of it were read.
    pub bytes: u64,
    /// How many layers it plans.
    pub layers: u64,
}

impl EventPayload for GcodeIndexedPayload {
    const KIND: &'static str = "gcode_indexed";
}

impl Sample for GcodeIndexedPayload {
    fn sample_full() -> Self {
        Self {
            file_name: FileName::sample_full(),
            bytes: 440_608,
            layers: 150,
        }
    }
}

/// Where a port failed while an event was being handled.
///
/// A closed set of exactly the sites at which a failure has nowhere else to be
/// recorded. The printer's action methods record theirs on the
/// [`ActionRecord`](crate::records::ActionRecord) the request minted, and a restoring
/// call records its own on the [`Intervention`](crate::records::Intervention) it was
/// expiring; those are not sites here, because a second record of them would be
/// a second version of one fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum PortFailureSite {
    /// Reading the printer's own state.
    PrinterSnapshot,
    /// Reading the job the printer reports it is running.
    PrinterJob,
    /// Writing the image the event arrived with.
    ImageWrite,
    /// Running the supervision turn the event prompted.
    SupervisionTurn,
    /// Taking a fresh frame from the camera, for a look at the print or for a
    /// periodic observation of it.
    CameraLook,
    /// Telling the detector that paused the print its detection was handled.
    DetectorAcknowledgement,
    /// Asking the failure detector whether it is answering, while it was
    /// scoring the print all the same.
    DetectorHealthCheck,
    /// Reading the failure detector's own record of the print's live
    /// prediction.
    DetectorScoringRead,
}

impl Sample for PortFailureSite {
    fn sample_full() -> Self {
        Self::PrinterSnapshot
    }
}

/// A port failed while one event was being handled.
///
/// The event is named rather than implied, so that a reader holding an event's
/// identifier reaches every failure recorded while that event was being
/// handled. A failure recorded here is one the handling survived: the event is
/// already in the history by the time any of these sites is reached, and the
/// loop goes on to handle the next event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PortFailurePayload {
    /// The event whose handling reached the failing call.
    pub event_id: EventId,
    /// Where it failed.
    pub site: PortFailureSite,
    /// What the port said about it, in the port's own words.
    pub detail: String,
}

impl EventPayload for PortFailurePayload {
    const KIND: &'static str = "port_failure";
}

impl Sample for PortFailurePayload {
    fn sample_full() -> Self {
        Self {
            event_id: EventId::sample_full(),
            site: PortFailureSite::sample_full(),
            detail: "the printer is unreachable: connection refused".to_owned(),
        }
    }
}

/// Every kind of the printer timeline: prints starting and ending, what they
/// took from a spool, every change to the spool ledger, every change the
/// printer watch finds in the machine, every recovery, the operator's word
/// that the bed is clear, and every check of the camera on the empty sheet,
/// whose payload the server declares.
pub const TIMELINE_KINDS: [&str; 25] = [
    PrintStartedPayload::KIND,
    PrintEndedPayload::KIND,
    FilamentConsumedPayload::KIND,
    SpoolRegisteredPayload::KIND,
    SpoolLoadedPayload::KIND,
    SpoolUnloadedPayload::KIND,
    SpoolAdjustedPayload::KIND,
    SpoolRetiredPayload::KIND,
    SpoolCommandRejectedPayload::KIND,
    SpoolUnverifiedPayload::KIND,
    FilamentChangeSignalledPayload::KIND,
    UnaccountedPrintPayload::KIND,
    PreflightCheckedPayload::KIND,
    ChargePendedPayload::KIND,
    PrintUntrackedPayload::KIND,
    FileTallyRebaselinedPayload::KIND,
    PrinterConnectionChangedPayload::KIND,
    PrinterResetPayload::KIND,
    UnattendedPrinterActivityPayload::KIND,
    DetectorHealthChangedPayload::KIND,
    RecoveryRequestedPayload::KIND,
    RecoveryExecutedPayload::KIND,
    RecoveryRejectedPayload::KIND,
    BedClearAssertedPayload::KIND,
    CAMERA_CHECKED_KIND,
];

/// A fixed spool identifier the timeline's samples share.
fn sample_spool_id() -> SpoolId {
    SpoolId::sample_full()
}

/// The reason the timeline's samples of a spool command carry.
fn sample_reason() -> String {
    "the spool on the shelf changed".to_owned()
}

/// A print started.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrintStartedPayload {
    /// The file being printed, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// The action that started it; absent when the print was observed rather
    /// than started through this system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<ActionId>,
    /// The spool loaded on each tool as it started.
    pub loaded: Vec<LoadedSpool>,
    /// The filament check made before it started, when one was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preflight: Option<Preflight>,
    /// The camera check its manifest named, which every check of the print is
    /// drawn through; absent when it named none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_check: Option<CameraCheckId>,
}

impl EventPayload for PrintStartedPayload {
    const KIND: &'static str = "print_started";
}

impl Sample for PrintStartedPayload {
    fn sample_full() -> Self {
        Self {
            file_name: Some("benchy.gcode".to_owned()),
            started_by: Some(ActionId::sample_full()),
            loaded: vec![LoadedSpool::sample_full()],
            preflight: Some(Preflight::sample_full()),
            camera_check: Some(CameraCheckId::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            file_name: None,
            started_by: None,
            loaded: Vec::new(),
            preflight: None,
            camera_check: None,
        }
    }
}

/// A print ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrintEndedPayload {
    /// How it ended.
    pub outcome: PrintOutcome,
    /// The state the printer was in as it ended.
    pub state: PrinterState,
    /// Why it ended, in the words the end was recorded with.
    pub reason: String,
    /// How far into its file it last read, when that was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_position: Option<FilePosition>,
}

impl EventPayload for PrintEndedPayload {
    const KIND: &'static str = "print_ended";
}

impl Sample for PrintEndedPayload {
    fn sample_full() -> Self {
        Self {
            outcome: PrintOutcome::Cancelled,
            state: PrinterState::Cancelling,
            reason: "the operator cancelled it".to_owned(),
            last_position: Some(FilePosition::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            outcome: PrintOutcome::Completed,
            state: PrinterState::Operational,
            reason: "finished".to_owned(),
            last_position: None,
        }
    }
}

/// Filament was charged against a spool, or recorded uncharged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct FilamentConsumedPayload {
    /// The durable identity of this debit.
    pub charge_key: ChargeKey,
    /// The tool that fed it, as its key names it.
    pub tool: i64,
    /// How the length was worked out.
    pub method: ChargeMethod,
    /// How much was fed, in millimetres.
    pub length_mm: f64,
    /// The spool charged and the whole calculation of what it was charged;
    /// absent when nothing was tracked on the tool, and the filament was
    /// recorded uncharged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charged: Option<ChargedFilament>,
    /// The file's analysed length for the tool, in millimetres, when it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysed_length_mm: Option<f64>,
    /// How far into the file the charge runs, when that was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<FilePosition>,
    /// Anything a reader needs to make sense of the figure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl EventPayload for FilamentConsumedPayload {
    const KIND: &'static str = "filament_consumed";
}

impl Sample for FilamentConsumedPayload {
    fn sample_full() -> Self {
        Self {
            charge_key: ChargeKey::sample_full(),
            tool: 0,
            method: ChargeMethod::GcodeExtrusion,
            length_mm: 1_000.0,
            charged: Some(ChargedFilament::sample_full()),
            analysed_length_mm: Some(5_120.0),
            position: Some(FilePosition::sample_full()),
            note: Some("charged up to the filament change".to_owned()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            charge_key: ChargeKey::sample_full(),
            tool: 0,
            method: ChargeMethod::SlicerEstimate,
            length_mm: 5_120.0,
            charged: None,
            analysed_length_mm: None,
            position: None,
            note: None,
        }
    }
}

/// A spool was registered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SpoolRegisteredPayload {
    /// The spool, as it was registered.
    pub spool: SpoolRecord,
    /// Who registered it.
    pub actor: Actor,
    /// Why.
    pub reason: String,
}

impl EventPayload for SpoolRegisteredPayload {
    const KIND: &'static str = "spool_registered";
}

impl Sample for SpoolRegisteredPayload {
    fn sample_full() -> Self {
        Self {
            spool: SpoolRecord::sample_full(),
            actor: Actor::Operator,
            reason: sample_reason(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            spool: SpoolRecord::sample_minimal(),
            ..Self::sample_full()
        }
    }
}

/// A spool was loaded onto a tool, or confirmed as never having left it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SpoolLoadedPayload {
    /// The spool loaded.
    pub spool_id: SpoolId,
    /// The tool, in the printer's own numbering.
    pub tool: i64,
    /// The spool the load swapped off the tool, when it was occupied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<SpoolId>,
    /// The pending charges the load took, each also its own
    /// `filament_consumed` event under its key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub took_pending: Vec<PendingTaken>,
    /// Every mark the load cleared, on either spool.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleared_marks: Vec<ClearedMark>,
    /// Who loaded it.
    pub actor: Actor,
    /// Why.
    pub reason: String,
}

impl EventPayload for SpoolLoadedPayload {
    const KIND: &'static str = "spool_loaded";
}

impl Sample for SpoolLoadedPayload {
    fn sample_full() -> Self {
        Self {
            spool_id: sample_spool_id(),
            tool: 0,
            replaced: Some(ClearedMark::sample_full().spool_id),
            took_pending: vec![PendingTaken::sample_full()],
            cleared_marks: vec![ClearedMark::sample_full()],
            actor: Actor::Operator,
            reason: sample_reason(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            replaced: None,
            took_pending: Vec::new(),
            cleared_marks: Vec::new(),
            ..Self::sample_full()
        }
    }
}

/// A spool was unloaded from its tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SpoolUnloadedPayload {
    /// The spool unloaded.
    pub spool_id: SpoolId,
    /// The tool it left.
    pub tool: i64,
    /// Who unloaded it.
    pub actor: Actor,
    /// Why.
    pub reason: String,
}

impl EventPayload for SpoolUnloadedPayload {
    const KIND: &'static str = "spool_unloaded";
}

impl Sample for SpoolUnloadedPayload {
    fn sample_full() -> Self {
        Self {
            spool_id: sample_spool_id(),
            tool: 0,
            actor: Actor::Operator,
            reason: sample_reason(),
        }
    }
}

/// A spool's remaining figure was corrected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SpoolAdjustedPayload {
    /// The spool corrected.
    pub spool_id: SpoolId,
    /// Its figure before, in grams, after any pending charge it took.
    pub remaining_before_g: f64,
    /// Its figure after, in grams.
    pub remaining_after_g: f64,
    /// The scale reading the figure was worked out from, when it was given as
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gross_g: Option<f64>,
    /// The pending charges the correction took first, each also its own
    /// `filament_consumed` event under its key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub took_pending: Vec<PendingTaken>,
    /// Every mark the correction cleared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cleared_marks: Vec<ClearedMark>,
    /// Who corrected it.
    pub actor: Actor,
    /// Why.
    pub reason: String,
}

impl EventPayload for SpoolAdjustedPayload {
    const KIND: &'static str = "spool_adjusted";
}

impl Sample for SpoolAdjustedPayload {
    fn sample_full() -> Self {
        Self {
            spool_id: sample_spool_id(),
            remaining_before_g: 742.5,
            remaining_after_g: 700.0,
            gross_g: Some(950.0),
            took_pending: vec![PendingTaken::sample_full()],
            cleared_marks: vec![ClearedMark {
                spool_id: sample_spool_id(),
                reason: UnverifiedReason::sample_full(),
            }],
            actor: Actor::Operator,
            reason: sample_reason(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            gross_g: None,
            took_pending: Vec::new(),
            cleared_marks: Vec::new(),
            ..Self::sample_full()
        }
    }
}

/// A spool was retired.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SpoolRetiredPayload {
    /// The spool retired.
    pub spool_id: SpoolId,
    /// Its figure as it was retired, in grams.
    pub remaining_g: f64,
    /// Who retired it.
    pub actor: Actor,
    /// Why.
    pub reason: String,
}

impl EventPayload for SpoolRetiredPayload {
    const KIND: &'static str = "spool_retired";
}

impl Sample for SpoolRetiredPayload {
    fn sample_full() -> Self {
        Self {
            spool_id: sample_spool_id(),
            remaining_g: 12.5,
            actor: Actor::Operator,
            reason: "the spool is empty".to_owned(),
        }
    }
}

/// A spool command was refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SpoolCommandRejectedPayload {
    /// The command, as it was asked for.
    pub command: SpoolCommand,
    /// The whole decision, carrying which refusal it was.
    pub decision: PolicyDecision,
}

impl EventPayload for SpoolCommandRejectedPayload {
    const KIND: &'static str = "spool_command_rejected";
}

impl Sample for SpoolCommandRejectedPayload {
    fn sample_full() -> Self {
        Self {
            command: SpoolCommand::sample_full(),
            decision: PolicyDecision::Rejected(crate::records::RejectionReason::SpoolRefused {
                cause: crate::records::SpoolRefusalCause::DensityRequired {
                    spool_id: None,
                    material: "PEEK".to_owned(),
                },
                message: "PEEK has no known density, so the spool needs one".to_owned(),
            }),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            command: SpoolCommand::sample_minimal(),
            ..Self::sample_full()
        }
    }
}

/// A spool was marked as one whose figure is in doubt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SpoolUnverifiedPayload {
    /// The spool marked.
    pub spool_id: SpoolId,
    /// Why its figure is in doubt.
    pub reason: UnverifiedReason,
}

impl EventPayload for SpoolUnverifiedPayload {
    const KIND: &'static str = "spool_unverified";
}

impl Sample for SpoolUnverifiedPayload {
    fn sample_full() -> Self {
        Self {
            spool_id: sample_spool_id(),
            reason: UnverifiedReason::sample_full(),
        }
    }
}

/// A filament change was signalled during a print.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct FilamentChangeSignalledPayload {
    /// The tool the change was signalled for, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<i64>,
    /// The spool that was on it, when one was tracked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spool_id: Option<SpoolId>,
    /// The kind of the alert that carried the signal.
    pub source_kind: EventKind,
    /// The position the spool was charged up to, and how fresh it is, when one
    /// was known; absent, there is no position and so no claim about one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<SignalPosition>,
    /// The index of the planned change the print stopped at, which the spool
    /// was charged up to the offset of; absent when no change was planned at
    /// that position, and on a record written before changes were planned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_change: Option<u32>,
}

/// The position a filament change charged up to, and how fresh it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SignalPosition {
    /// The position.
    pub position: FilePosition,
    /// Whether it was read when the signal was handled, or is the last one
    /// recorded before it.
    pub freshness: PositionFreshness,
}

/// How fresh the position a filament change charged up to is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum PositionFreshness {
    /// Read from the job as the signal was handled: where the spool stopped.
    ReadAtSignal,
    /// The last position recorded before the signal, the job reporting none
    /// as it was handled: the spool may have fed past it.
    LastRecorded,
}

impl EventPayload for FilamentChangeSignalledPayload {
    const KIND: &'static str = "filament_change_signalled";
}

impl Sample for FilamentChangeSignalledPayload {
    fn sample_full() -> Self {
        Self {
            tool: Some(0),
            spool_id: Some(sample_spool_id()),
            source_kind: EventKind::new("obico_printer_notification").expect("a kind name"),
            position: Some(SignalPosition {
                position: FilePosition::sample_full(),
                freshness: PositionFreshness::ReadAtSignal,
            }),
            planned_change: Some(0),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            tool: None,
            spool_id: None,
            position: None,
            planned_change: None,
            ..Self::sample_full()
        }
    }
}

/// What told the supervisor a print had reached one of its planned changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum PlannedChangeTrigger {
    /// A filament-change signal arrived with the job at the change.
    Signal,
    /// The job's file position stood at the change or just past it.
    Position,
}

/// A print reached one of the changes its G-code plans, and the printer is
/// waiting there for a person: recorded once per planned change of a print.
///
/// From this event to the change's `filament_change_planned_resumed`, no
/// supervision turn runs for the print, and a pause, a resume or an adjustment
/// is refused `planned_change_waiting` to every actor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(
    crate = "printobserver_types::schemars",
    transform = crate::gcode_index::null_is_sent
)]
pub struct FilamentChangePlannedReachedPayload {
    /// The change reached.
    pub change: PlannedChange,
    /// The colour of the stretch before it, as `#RRGGBB`; null when the file
    /// names none.
    pub previous_color: Option<String>,
    /// What told the supervisor it was reached.
    pub trigger: PlannedChangeTrigger,
    /// Where the job stood when it was.
    pub position: FilePosition,
    /// The spool charged up to the change: the one on tool 0; null when none
    /// was loaded.
    pub spool_id: Option<SpoolId>,
    /// The spool the print's manifest names for the stretch after the change;
    /// null when it names none.
    pub next_spool_id: Option<SpoolId>,
    /// The filament the stretch after the change feeds, in millimetres.
    pub next_segment_filament_mm: f64,
}

impl EventPayload for FilamentChangePlannedReachedPayload {
    const KIND: &'static str = "filament_change_planned_reached";
}

impl Sample for FilamentChangePlannedReachedPayload {
    fn sample_full() -> Self {
        Self {
            change: PlannedChange::sample_full(),
            previous_color: Some("#FFFFFF".to_owned()),
            trigger: PlannedChangeTrigger::Position,
            position: FilePosition::sample_full(),
            spool_id: Some(sample_spool_id()),
            next_spool_id: Some(sample_spool_id()),
            next_segment_filament_mm: 812.4,
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            previous_color: None,
            trigger: PlannedChangeTrigger::Signal,
            spool_id: None,
            next_spool_id: None,
            ..Self::sample_full()
        }]
    }
}

/// A print carried on from a planned change it was waiting at: its file
/// position moved past the change. Recorded once per change reached, and the
/// check it prompts runs at once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(
    crate = "printobserver_types::schemars",
    transform = crate::gcode_index::null_is_sent
)]
pub struct FilamentChangePlannedResumedPayload {
    /// The change the print carried on from.
    pub change: PlannedChange,
    /// The colour of the stretch before it, as `#RRGGBB`; null when the file
    /// names none.
    pub previous_color: Option<String>,
    /// How long the print waited at it, in whole seconds.
    pub waited_s: i64,
    /// Where the job stood when it was found to have carried on.
    pub position: FilePosition,
}

impl EventPayload for FilamentChangePlannedResumedPayload {
    const KIND: &'static str = "filament_change_planned_resumed";
}

impl Sample for FilamentChangePlannedResumedPayload {
    fn sample_full() -> Self {
        Self {
            change: PlannedChange::sample_full(),
            previous_color: Some("#FFFFFF".to_owned()),
            waited_s: 412,
            position: FilePosition::sample_full(),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            previous_color: None,
            ..Self::sample_full()
        }]
    }
}

/// Why the printer stopped a print by itself, waiting at its own screen for a
/// person: a stop this program did not ask for and the print's G-code does not
/// plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum PrinterStopCause {
    /// Its extruder's motor stalled: it parked the head and waits for a person
    /// to purge and continue.
    ExtruderStall,
    /// It asked for a filament change the G-code does not plan.
    FilamentRequest,
    /// It paused the print itself, with no pause asked for here and none
    /// planned in the file.
    PrinterRequest,
}

/// What holds a stopped print now, which decides what a resume may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum PrinterStopHolder {
    /// The printer's own screen, waiting inside its own command for a person
    /// to press Continue there: a resume or a heat sent now would only queue
    /// behind it.
    PrinterScreen,
    /// `OctoPrint`, which says the job is paused: an operator's approved
    /// resume is sent.
    Octoprint,
}

/// The printer stopped a print by itself and waits at its own screen for a
/// person. Recorded once per stop, within seconds of the printer saying so.
///
/// From this event to the stop's `printer_stop_ended`, the print is given no
/// timed supervision turn, and a pause or an adjustment is refused
/// `printer_stop_waiting` to every actor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrinterStopReachedPayload {
    /// Why it stopped.
    pub cause: PrinterStopCause,
    /// The layer it stopped in, counting the first as 1, read from the print's
    /// own G-code at the job's position; absent when the file could not be
    /// read there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<u32>,
    /// That same layer's height, in millimetres; absent when the file states
    /// none for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_mm: Option<f64>,
    /// Tool 0's target as it stopped, in degrees Celsius; absent when the
    /// printer reported none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nozzle_target_c: Option<f64>,
    /// Why it stopped and what to do at its screen, in one or two plain
    /// sentences for a person.
    pub message: String,
}

impl EventPayload for PrinterStopReachedPayload {
    const KIND: &'static str = "printer_stop_reached";
}

impl Sample for PrinterStopReachedPayload {
    fn sample_full() -> Self {
        Self {
            cause: PrinterStopCause::ExtruderStall,
            layer: Some(138),
            z_mm: Some(19.0),
            nozzle_target_c: Some(240.0),
            message: "The printer stopped itself: its extruder motor stalled at layer 138 (Z \
                      19.00 mm). It is parked and waiting at its screen. Purge there until \
                      plastic flows cleanly, clear the strings off the part, then press \
                      Continue."
                .to_owned(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            layer: None,
            z_mm: None,
            nozzle_target_c: None,
            ..Self::sample_full()
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![
            Self {
                cause: PrinterStopCause::FilamentRequest,
                ..Self::sample_full()
            },
            Self {
                cause: PrinterStopCause::PrinterRequest,
                ..Self::sample_full()
            },
        ]
    }
}

/// A printer stop is still waiting for a person: a reminder, the first at 10
/// minutes and the second at 25, before the printer lets its nozzle go cold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrinterStopWaitingPayload {
    /// The stop's `printer_stop_reached` event.
    pub stop_event_id: EventId,
    /// Which reminder this is: 1 at 10 minutes, 2 at 25.
    pub reminder: u32,
    /// How long the printer has waited, in whole seconds.
    pub waited_s: i64,
    /// What tool 0's heater reads now, in degrees Celsius; absent when the
    /// printer reported nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nozzle_c: Option<f64>,
    /// Whether the printer reports its nozzle target at 0 C now.
    pub nozzle_heater_off: bool,
    /// How long it has waited and what to do at its screen, for a person.
    pub message: String,
}

impl EventPayload for PrinterStopWaitingPayload {
    const KIND: &'static str = "printer_stop_waiting";
}

impl Sample for PrinterStopWaitingPayload {
    fn sample_full() -> Self {
        Self {
            stop_event_id: EventId::sample_full(),
            reminder: 1,
            waited_s: 600,
            nozzle_c: Some(239.6),
            nozzle_heater_off: false,
            message: "The printer has waited at its screen for 10 minutes since its extruder \
                      motor stalled at layer 138 (Z 19.00 mm). Purge there until plastic flows \
                      cleanly, clear the strings off the part, then press Continue."
                .to_owned(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            nozzle_c: None,
            ..Self::sample_full()
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            reminder: 2,
            waited_s: 1500,
            nozzle_heater_off: true,
            ..Self::sample_full()
        }]
    }
}

/// A printer stop is over: the print moved on from where it stood, or the
/// print ended. Recorded once per stop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrinterStopEndedPayload {
    /// The stop's `printer_stop_reached` event.
    pub stop_event_id: EventId,
    /// How long the printer waited, in whole seconds.
    pub waited_s: i64,
    /// Whether the printer reported its nozzle target at 0 C at any time
    /// during the stop.
    pub nozzle_heater_off: bool,
    /// That the print is moving again and how long it waited, in one plain
    /// sentence for a person.
    pub message: String,
}

impl EventPayload for PrinterStopEndedPayload {
    const KIND: &'static str = "printer_stop_ended";
}

impl Sample for PrinterStopEndedPayload {
    fn sample_full() -> Self {
        Self {
            stop_event_id: EventId::sample_full(),
            waited_s: 754,
            nozzle_heater_off: false,
            message: "The print is moving again after the printer waited 12 minutes.".to_owned(),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            nozzle_heater_off: true,
            ..Self::sample_full()
        }]
    }
}

/// A printer stop that is waiting now, as the status read and the supervision
/// context state it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrinterStop {
    /// Why the printer stopped.
    pub cause: PrinterStopCause,
    /// When the stop was recorded.
    pub since: Timestamp,
    /// What holds the print now.
    pub held_by: PrinterStopHolder,
    /// Whether the printer reports its nozzle target at 0 C now.
    pub nozzle_heater_off: bool,
}

impl Sample for PrinterStop {
    fn sample_full() -> Self {
        Self {
            cause: PrinterStopCause::ExtruderStall,
            since: Timestamp::sample_full(),
            held_by: PrinterStopHolder::PrinterScreen,
            nozzle_heater_off: false,
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            cause: PrinterStopCause::PrinterRequest,
            held_by: PrinterStopHolder::Octoprint,
            nozzle_heater_off: true,
            ..Self::sample_full()
        }]
    }
}

/// Who resumed a print. Any resume printobserver did not make itself is the
/// operator's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ResumedBy {
    /// A person: through printobserver as the operator, in `OctoPrint`, at
    /// the printer's screen, or anywhere else printobserver did not resume it.
    Operator,
    /// The supervising agent, through printobserver.
    Agent,
    /// printobserver itself, such as the resume an adjustment under the
    /// detector's pause earns.
    System,
}

/// Where a resume was made, claimed only as far as the evidence shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ResumeRoute {
    /// Through printobserver: it sent the resume.
    Printobserver,
    /// In `OctoPrint`: a read found `OctoPrint` itself resuming the job, or its
    /// terminal showed it sending the printer's own resume, and printobserver
    /// sent no resume.
    Octoprint,
    /// At the printer: its terminal asked its host to resume, or it carried
    /// on from a stop held at its own screen.
    Printer,
    /// Nothing shows where.
    Unknown,
}

/// A print paused with no pause asked for through printobserver. Recorded once
/// for each such pause; a planned filament change and a stop the printer is
/// known to have made itself, for a stall or for filament, keep their own events
/// and are never one of these. A pause the printer asks its host for is one of
/// these beside its `printer_stop_reached`, because the printer sends the same
/// line whether somebody paused it at its screen or it paused by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrintPausedPayload {
    /// Who paused it, by the rule a resume's `resumed_by` is given by: any
    /// pause printobserver did not make itself is the operator's.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    pub paused_by: ResumedBy,
    /// Where it was paused: `printer` when the printer asked its host to
    /// pause, `octoprint` when the printer's terminal was read throughout and
    /// showed it asking for none, and `unknown` when nothing shows where.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    pub route: ResumeRoute,
    /// What paused the print, and where when that is known, in one plain
    /// sentence for a person.
    pub message: String,
}

impl EventPayload for PrintPausedPayload {
    const KIND: &'static str = "print_paused";
}

impl Sample for PrintPausedPayload {
    fn sample_full() -> Self {
        Self {
            paused_by: ResumedBy::Operator,
            route: ResumeRoute::Octoprint,
            message: "The print was paused in OctoPrint, not by printobserver.".to_owned(),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![
            Self {
                route: ResumeRoute::Printer,
                ..Self::sample_full()
            },
            Self {
                route: ResumeRoute::Unknown,
                ..Self::sample_full()
            },
        ]
    }
}

/// What a resume carried the print on from: the pause or the printer stop it
/// ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct ResumedOver {
    /// The reason given for the pause, or what stopped the printer.
    pub reason: String,
    /// The event the pause or the stop was recorded as.
    pub event_id: EventId,
}

impl Sample for ResumedOver {
    fn sample_full() -> Self {
        Self {
            reason: "the layers since the change are the wrong colour".to_owned(),
            event_id: EventId::sample_full(),
        }
    }
}

/// A print carried on after a pause or a printer stop. Recorded once for each
/// resume, however it was made; a planned change's own
/// `filament_change_planned_resumed` is never one of these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrintResumedPayload {
    /// Who resumed it.
    pub resumed_by: ResumedBy,
    /// Where it was resumed.
    pub route: ResumeRoute,
    /// How long it was held, in whole seconds.
    pub paused_s: i64,
    /// The pause or the printer stop it ended; absent when nothing recorded
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_over: Option<ResumedOver>,
    /// Who resumed the print, where when that is known, after how long and
    /// over what, in one plain sentence for a person.
    pub message: String,
}

impl EventPayload for PrintResumedPayload {
    const KIND: &'static str = "print_resumed";
}

impl Sample for PrintResumedPayload {
    fn sample_full() -> Self {
        Self {
            resumed_by: ResumedBy::Operator,
            route: ResumeRoute::Octoprint,
            paused_s: 312,
            resumed_over: Some(ResumedOver::sample_full()),
            message: "A person resumed the print in OctoPrint after 5 minutes, over the \
                      agent's pause: the layers since the change are the wrong colour."
                .to_owned(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            route: ResumeRoute::Unknown,
            resumed_over: None,
            message: "A person resumed the print after 5 minutes.".to_owned(),
            ..Self::sample_full()
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![
            Self {
                resumed_by: ResumedBy::Agent,
                route: ResumeRoute::Printobserver,
                ..Self::sample_full()
            },
            Self {
                resumed_by: ResumedBy::System,
                route: ResumeRoute::Printobserver,
                ..Self::sample_full()
            },
            Self {
                route: ResumeRoute::Printer,
                ..Self::sample_full()
            },
        ]
    }
}

/// The print's latest resume, as the supervision context states it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct LastResume {
    /// Who resumed it.
    pub resumed_by: ResumedBy,
    /// How long ago, in whole seconds.
    pub ago_s: i64,
    /// The pause or the printer stop it ended; absent when nothing recorded
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_over: Option<ResumedOver>,
    /// Whether the print counts as moving since it was resumed: the printer
    /// said it carried on, or the job's file position advanced as far as shows
    /// it. That is the print running on, and nothing about where a part is. Until it has, the print has not caught up: the file position,
    /// the layer and the frame may all still be from before.
    pub file_position_advanced: bool,
}

impl Sample for LastResume {
    fn sample_full() -> Self {
        Self {
            resumed_by: ResumedBy::Operator,
            ago_s: 40,
            resumed_over: Some(ResumedOver::sample_full()),
            file_position_advanced: false,
        }
    }

    fn sample_minimal() -> Self {
        Self {
            resumed_over: None,
            ..Self::sample_full()
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            resumed_by: ResumedBy::Agent,
            file_position_advanced: true,
            ..Self::sample_full()
        }]
    }
}

/// A print this system never saw was found in the printer's own tally.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct UnaccountedPrintPayload {
    /// The file that was printed.
    pub file_name: String,
    /// When it was printed, when the printer says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printed_at: Option<Timestamp>,
    /// Whether it completed.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    pub success: bool,
    /// Whether it was charged against a spool.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    pub charged: bool,
}

impl EventPayload for UnaccountedPrintPayload {
    const KIND: &'static str = "unaccounted_print";
}

impl Sample for UnaccountedPrintPayload {
    fn sample_full() -> Self {
        Self {
            file_name: "benchy.gcode".to_owned(),
            printed_at: Some(Timestamp::sample_full()),
            success: true,
            charged: true,
        }
    }

    fn sample_minimal() -> Self {
        Self {
            printed_at: None,
            success: false,
            charged: false,
            ..Self::sample_full()
        }
    }
}

/// The filament check before a start was made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PreflightCheckedPayload {
    /// What the check found.
    pub preflight: Preflight,
    /// The start it was made for, when it was made for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<ActionId>,
}

impl EventPayload for PreflightCheckedPayload {
    const KIND: &'static str = "preflight_checked";
}

impl Sample for PreflightCheckedPayload {
    fn sample_full() -> Self {
        Self {
            preflight: Preflight::sample_full(),
            action_id: Some(ActionId::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            action_id: None,
            ..Self::sample_full()
        }
    }
}

/// Filament a tool fed after an unconfirmed filament change was held for the
/// next spool loaded onto that tool, or confirmed on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct ChargePendedPayload {
    /// What was held.
    pub pending: PendingCharge,
}

impl EventPayload for ChargePendedPayload {
    const KIND: &'static str = "charge_pended";
}

impl Sample for ChargePendedPayload {
    fn sample_full() -> Self {
        Self {
            pending: PendingCharge::sample_full(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            pending: PendingCharge::sample_minimal(),
        }
    }
}

/// A print that was already open when spool tracking was installed: it is
/// never charged, and this says why it carries no charge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrintUntrackedPayload {
    /// Why the print carries no charge.
    pub reason: String,
}

impl EventPayload for PrintUntrackedPayload {
    const KIND: &'static str = "print_untracked";
}

impl Sample for PrintUntrackedPayload {
    fn sample_full() -> Self {
        Self {
            reason: "the print was already running when spool tracking was installed".to_owned(),
        }
    }
}

/// What became of the prints a file's new tally generation counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum RebaselineDisposition {
    /// They were accounted as prints this system never saw.
    Accounted,
    /// It could not be told which of them this system already settled, so the
    /// loaded spool was marked unverified rather than charged on a guess.
    Unverified,
}

impl Sample for RebaselineDisposition {
    fn sample_full() -> Self {
        Self::Unverified
    }
}

/// The printer's tally for a file went down — the file was deleted and
/// uploaded again — so the file's tally generation advanced, and the new count
/// is that generation's growth from zero.
///
/// The rebaseline itself marks no spool; only an `unverified` disposition does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct FileTallyRebaselinedPayload {
    /// The file whose tally went down.
    pub file_name: String,
    /// Where it lives, in the printer's own vocabulary.
    pub origin: String,
    /// The generation the tally was in.
    pub old_generation: u32,
    /// The generation it is in now.
    pub new_generation: u32,
    /// The completed prints the old tally counted.
    pub old_successes: i64,
    /// The failed prints the old tally counted.
    pub old_failures: i64,
    /// The completed prints the new tally counts.
    pub new_successes: i64,
    /// The failed prints the new tally counts.
    pub new_failures: i64,
    /// What became of the prints the new generation counts.
    pub disposition: RebaselineDisposition,
}

impl EventPayload for FileTallyRebaselinedPayload {
    const KIND: &'static str = "file_tally_rebaselined";
}

impl Sample for FileTallyRebaselinedPayload {
    fn sample_full() -> Self {
        Self {
            file_name: "benchy.gcode".to_owned(),
            origin: "local".to_owned(),
            old_generation: 0,
            new_generation: 1,
            old_successes: 5,
            old_failures: 1,
            new_successes: 1,
            new_failures: 0,
            disposition: RebaselineDisposition::Unverified,
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            disposition: RebaselineDisposition::Accounted,
            ..Self::sample_full()
        }]
    }
}

/// The printer's connection changed into or out of `offline` or `error`: a
/// serial disconnect, a reconnect, a printer error.
///
/// The printer's rather than any print's, so it is written with no print.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrinterConnectionChangedPayload {
    /// The state the previous read found.
    pub from: PrinterState,
    /// The state this read found.
    pub to: PrinterState,
    /// What the watch read, in words.
    pub detail: String,
}

impl EventPayload for PrinterConnectionChangedPayload {
    const KIND: &'static str = "printer_connection_changed";
}

impl Sample for PrinterConnectionChangedPayload {
    fn sample_full() -> Self {
        Self {
            from: PrinterState::Printing,
            to: PrinterState::Offline,
            detail: "the printer reports Offline after error: SerialTimeoutException: ".to_owned(),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            from: PrinterState::Offline,
            to: PrinterState::Operational,
            detail: "the printer reports Operational".to_owned(),
        }]
    }
}

/// The printer reset: its firmware restarted, and whatever it held is gone.
///
/// Recorded on each reset the printer pushed, one while idle included, which
/// changes nothing a read of its state reports. The printer's rather than any
/// print's, so it is written with no print; `during_print` names the print it
/// happened during, when one was running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PrinterResetPayload {
    /// The print that was running when it reset, `null` when none was.
    #[serde(default)]
    pub during_print: Option<PrintId>,
    /// What the watch knew of it, in words.
    pub detail: String,
}

impl EventPayload for PrinterResetPayload {
    const KIND: &'static str = "printer_reset";
}

impl Sample for PrinterResetPayload {
    fn sample_full() -> Self {
        Self {
            during_print: Some(PrintId::sample_full()),
            detail: "the printer pushed a reset".to_owned(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            during_print: None,
            detail: "the printer pushed a reset".to_owned(),
        }
    }
}

/// One tool heater whose target was above zero.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct HeatedTool {
    /// The tool's number.
    pub tool: i64,
    /// Its target, in degrees Celsius.
    pub target_c: f64,
}

impl Sample for HeatedTool {
    fn sample_full() -> Self {
        Self {
            tool: 0,
            target_c: 215.0,
        }
    }
}

/// The printer heated or moved with no job running, soon after a print ended
/// `interrupted` or `failed`.
///
/// A transition rather than a reading: written once when such activity begins,
/// and again only when what it reports changes. The printer's rather than any
/// print's, so it is written with no print; `last_print_id` names the print it
/// came after.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct UnattendedPrinterActivityPayload {
    /// The print that ended before it.
    pub last_print_id: PrintId,
    /// Every tool whose target is above zero.
    pub tools: Vec<HeatedTool>,
    /// The bed's target, when it is above zero; `null` otherwise.
    #[serde(default)]
    pub bed_target_c: Option<f64>,
    /// Whether the print head moved since the last position read, `null` when
    /// no position could be read.
    #[serde(default)]
    pub moved: Option<bool>,
    /// What the watch read, in words.
    pub detail: String,
}

impl EventPayload for UnattendedPrinterActivityPayload {
    const KIND: &'static str = "unattended_printer_activity";
}

impl Sample for UnattendedPrinterActivityPayload {
    fn sample_full() -> Self {
        Self {
            last_print_id: PrintId::sample_full(),
            tools: vec![HeatedTool::sample_full()],
            bed_target_c: Some(60.0),
            moved: Some(true),
            detail: "tool 0 is heating to 215 °C with no job running".to_owned(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            last_print_id: PrintId::sample_full(),
            tools: Vec::new(),
            bed_target_c: None,
            moved: None,
            detail: "the print head moved with no job running".to_owned(),
        }
    }
}

/// What a check of the failure detector's own health found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum DetectorStatus {
    /// It answered its health check.
    Available,
    /// It did not: refused, reset, answered otherwise, or not in time.
    Unavailable,
}

impl Sample for DetectorStatus {
    fn sample_full() -> Self {
        Self::Unavailable
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::Available]
    }
}

/// The failure detector's own health changed.
///
/// The printer's rather than any print's, so it is written with no print.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct DetectorHealthChangedPayload {
    /// What the check found.
    pub status: DetectorStatus,
    /// What it was answered, in words.
    pub detail: String,
}

impl EventPayload for DetectorHealthChangedPayload {
    const KIND: &'static str = "detector_health_changed";
}

impl Sample for DetectorHealthChangedPayload {
    fn sample_full() -> Self {
        Self {
            status: DetectorStatus::Unavailable,
            detail: "the detector's health check answered 503".to_owned(),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            status: DetectorStatus::Available,
            detail: "the detector's health check answered 200".to_owned(),
        }]
    }
}

/// A recovery action was asked for.
///
/// The printer's rather than any print's, so it is written with no print.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct RecoveryRequestedPayload {
    /// What was asked for.
    pub action: RecoveryAction,
    /// Who asked.
    pub actor: Actor,
    /// Why.
    pub reason: String,
    /// The operator's standing word that the bed is clear this request is
    /// decided on in place of an assertion of its own, when it is: the
    /// `bed_clear_asserted` event recording it. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bed_clear: Option<EventId>,
}

impl EventPayload for RecoveryRequestedPayload {
    const KIND: &'static str = "recovery_requested";
}

impl Sample for RecoveryRequestedPayload {
    fn sample_full() -> Self {
        Self {
            action: RecoveryAction::sample_full(),
            actor: Actor::Operator,
            reason: "free the nozzle from the part".to_owned(),
            bed_clear: Some(EventId::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            bed_clear: None,
            ..Self::sample_full()
        }
    }
}

/// A recovery action reached the printer, and what the printer made of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct RecoveryExecutedPayload {
    /// What was asked for.
    pub action: RecoveryAction,
    /// Who asked.
    pub actor: Actor,
    /// Why.
    pub reason: String,
    /// What the printer made of it.
    pub outcome: crate::records::ExecutionOutcome,
    /// The operator's standing word that the bed is clear this action was
    /// carried out on in place of an assertion of its own, when it was: the
    /// `bed_clear_asserted` event recording it. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bed_clear: Option<EventId>,
}

impl EventPayload for RecoveryExecutedPayload {
    const KIND: &'static str = "recovery_executed";
}

impl Sample for RecoveryExecutedPayload {
    fn sample_full() -> Self {
        Self {
            action: RecoveryAction::RecoverLift { mm: 10.0 },
            actor: Actor::Operator,
            reason: "free the nozzle from the part".to_owned(),
            outcome: crate::records::ExecutionOutcome::Succeeded,
            bed_clear: Some(EventId::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            bed_clear: None,
            ..Self::sample_full()
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            outcome: crate::records::ExecutionOutcome::Failed {
                reason: "the printer is unreachable: connection refused".to_owned(),
            },
            ..Self::sample_full()
        }]
    }
}

/// A recovery action was refused, and reached nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct RecoveryRejectedPayload {
    /// What was asked for.
    pub action: RecoveryAction,
    /// Who asked.
    pub actor: Actor,
    /// Why.
    pub reason: String,
    /// Why it was refused.
    pub rejection: RecoveryRejection,
}

impl EventPayload for RecoveryRejectedPayload {
    const KIND: &'static str = "recovery_rejected";
}

impl Sample for RecoveryRejectedPayload {
    fn sample_full() -> Self {
        Self {
            action: RecoveryAction::RecoverPark {
                clearance_asserted: false,
            },
            actor: Actor::Operator,
            reason: "move the head off the part".to_owned(),
            rejection: RecoveryRejection::sample_full(),
        }
    }
}

/// The operator's word that the bed is clear: nothing is on it that homing Z
/// could crush or a move over the part could strike.
///
/// The printer's rather than any print's, so it is written with no print. It
/// stands until the next `print_started`, whichever way that print started,
/// and while it stands a recovery that needs the bed or the nozzle clear is
/// decided as though it carried the operator's assertion — read back out of
/// the event log, so a server started again holds it as the one before did.
/// Only the operator records one: an assertion is a person's word for what
/// they can see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct BedClearAssertedPayload {
    /// Who said so: the operator, the one actor whose word this records.
    pub actor: BedClearActor,
    /// Why they say so.
    pub reason: String,
}

/// The operator kept one setting for a print, or released it.
///
/// Its source is the operator, the one actor who may. While a setting is kept
/// the agent may not change it ([`crate::holds`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SettingHeldPayload {
    /// The setting.
    pub setting: printobserver_printer_api::Adjustable,
    /// Whether it was kept: `false` when it was released.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    #[schemars(extend("x-two-valued-fact" = true))]
    pub held: bool,
    /// Why.
    pub reason: String,
    /// What it stood at then, when that was known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<crate::holds::HeldValue>,
}

impl EventPayload for SettingHeldPayload {
    const KIND: &'static str = "setting_held";
}

impl Sample for SettingHeldPayload {
    fn sample_full() -> Self {
        Self {
            setting: printobserver_printer_api::Adjustable::ChamberFan,
            held: true,
            reason: "the filtration fan cools this print and the others stay still".to_owned(),
            value: Some(crate::holds::HeldValue::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            held: false,
            reason: "the agent may set them again".to_owned(),
            value: None,
            ..Self::sample_full()
        }
    }
}

/// Who may say the bed is clear: the operator, and no other actor.
///
/// Its own type rather than [`Actor`], so that a record of the agent's or the
/// system's word that the bed is clear is one no value can spell. On the wire
/// it is `"operator"`, as [`Actor::Operator`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum BedClearActor {
    /// A person: the operator.
    Operator,
}

impl BedClearActor {
    /// The actor this is, in the vocabulary every other record names actors in.
    #[must_use]
    pub const fn actor(self) -> Actor {
        match self {
            Self::Operator => Actor::Operator,
        }
    }
}

impl EventPayload for BedClearAssertedPayload {
    const KIND: &'static str = "bed_clear_asserted";
}

impl Sample for BedClearAssertedPayload {
    fn sample_full() -> Self {
        Self {
            actor: BedClearActor::Operator,
            reason: "the cancelled print is off the bed and nothing else is on it".to_owned(),
        }
    }
}
