//! What an actor is allowed to ask for, and the decision taken on one request.

use std::collections::BTreeMap;

use printobserver_printer_api::{Adjustable, PauseTransition, PrinterState};
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::{EventId, Range, Timestamp};

use crate::kinds::PrinterStopCause;

use super::action::{ActionKind, ActorClass};
use super::camera_check::CameraCheckObjection;
use super::ids::{CameraCheckId, InterventionId, SpoolId};
use super::preflight::{MaterialObjection, SheetObjection};
use super::spool::UnverifiedReason;

/// Server configuration: what any actor may ask for at all.
///
/// This is the operator's safety envelope. It is a different contract from the
/// plausibility ranges [`Reported`](printobserver_types::Reported) fields carry, is narrower
/// by orders of magnitude, and the two are never intersected, compared or
/// substituted for one another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SafetyEnvelope {
    /// The range each adjustable may be set to, inclusive.
    pub allowed: BTreeMap<Adjustable, Range>,
    /// The actions each actor class may request at all.
    pub actions: BTreeMap<ActorClass, Vec<ActionKind>>,
    /// The minimum interval between two agent actions that change the machine,
    /// in whole seconds. An acknowledgement neither waits on it nor restarts it.
    pub agent_min_interval_s: i64,
    /// The fixed limits the agent's own corrections are held to beside the
    /// ranges above, whatever it asks; absent means
    /// [`AgentCorrection::default`]'s. An operator is held to the ranges alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_correction: Option<AgentCorrection>,
}

impl SafetyEnvelope {
    /// The limits the agent's corrections are held to: the configured ones,
    /// or the defaults when the configuration names none.
    #[must_use]
    pub fn agent_correction(&self) -> AgentCorrection {
        self.agent_correction.unwrap_or_default()
    }
}

/// The limits the agent's own corrections are held to, beside the envelope's
/// ranges: `[safety.agent_correction]`, which names both or is left out.
///
/// The agent never sets the nozzle above the target the print's own file holds
/// it at where the print is now, nor more than `nozzle_below_file_c` below it,
/// and never slows the print below `feedrate_min`. The file's target is the one
/// in force at the job's current file position, so both nozzle limits move
/// with a target the file sets, once the print reaches its line.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct AgentCorrection {
    /// How far below the file's own nozzle target the agent may set the
    /// nozzle, in degrees Celsius.
    pub nozzle_below_file_c: f64,
    /// The lowest feedrate factor the agent may set, one meaning one hundred
    /// percent.
    pub feedrate_min: f64,
}

/// The agent's nozzle limit below the file's target when none is configured.
pub const DEFAULT_NOZZLE_BELOW_FILE_C: f64 = 10.0;

/// The agent's lowest feedrate factor when none is configured.
pub const DEFAULT_AGENT_FEEDRATE_MIN: f64 = 0.6;

impl Default for AgentCorrection {
    fn default() -> Self {
        Self {
            nozzle_below_file_c: DEFAULT_NOZZLE_BELOW_FILE_C,
            feedrate_min: DEFAULT_AGENT_FEEDRATE_MIN,
        }
    }
}

/// The envelope intersected with the print's manifest.
///
/// This is what context reports, so that the agent can see its own limits
/// before it asks. Computing one is the supervision core's; this crate declares
/// the shape and nothing that produces it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct EffectiveBounds {
    /// The range each adjustable may be set to, inclusive.
    pub allowed: BTreeMap<Adjustable, Range>,
}

/// Why a request was refused.
///
/// Each rejection is a distinct variant, so a consumer distinguishes them by
/// matching rather than by reading a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum RejectionReason {
    /// The value asked for is outside the range allowed for that adjustable.
    OutOfBounds {
        /// The adjustable that was asked for.
        adjustable: Adjustable,
        /// The value that was asked for.
        requested: f64,
        /// The range that was allowed.
        allowed: Range,
    },
    /// This actor class may not request this action at all.
    ActorMayNotRequest {
        /// The class of the actor that asked.
        actor_class: ActorClass,
        /// The action they asked for.
        action: ActionKind,
    },
    /// The operator keeps this setting for the print, so the agent may not
    /// change it until they release it.
    HeldByOperator {
        /// The setting they keep.
        adjustable: Adjustable,
    },
    /// There is no active print to act on.
    NoActivePrint,
    /// The printer is not in a state this action is valid from.
    InvalidFromState {
        /// The state the printer is in.
        state: PrinterState,
    },
    /// The agent's minimum interval has not elapsed.
    MinIntervalNotElapsed {
        /// The minimum interval, in whole seconds.
        interval_s: i64,
        /// How long it has been since the last agent action, in whole seconds.
        since_last_s: i64,
    },
    /// The adjustable is not one this printer has.
    UnsupportedAdjustable {
        /// The adjustable this printer cannot express.
        adjustable: Adjustable,
    },
    /// A start was refused because the spool on one tool holds less than the
    /// print needs and its buffer.
    InsufficientFilament {
        /// The tool whose spool is short.
        tool: i64,
        /// The spool loaded on it.
        spool_id: SpoolId,
        /// That spool's name.
        spool_name: String,
        /// What the print needs from it, in grams.
        required_g: f64,
        /// The margin asked for beyond that, in grams.
        buffer_g: f64,
        /// What the spool holds, in grams.
        remaining_g: f64,
        /// The spool's oldest mark, when the short spool is also unverified.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unverified: Option<UnverifiedReason>,
        /// The stretch of a file with planned changes the spool is short for;
        /// absent for a file that plans none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segment: Option<u32>,
    },
    /// A start was refused because the spool on one tool is unverified.
    UnverifiedSpool {
        /// The tool whose spool is unverified.
        tool: i64,
        /// The spool loaded on it.
        spool_id: SpoolId,
        /// That spool's name.
        spool_name: String,
        /// The spool's oldest mark.
        reason: UnverifiedReason,
        /// The stretch of a file with planned changes the spool is named for;
        /// absent for a file that plans none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segment: Option<u32>,
    },
    /// A start was refused because `OctoPrint`'s analysis of the file had not
    /// appeared when the start's wait for it elapsed.
    AnalysisUnavailable {
        /// The file that has no analysis.
        file_name: String,
        /// How long the start waited for one, in whole seconds.
        waited_s: u64,
    },
    /// A start was refused because its file was sliced for another material
    /// than the spool loaded on tool 0, names none, or could not be read.
    MaterialRefused {
        /// What the material check objected to, with what it compared.
        objection: MaterialObjection,
    },
    /// A start was refused because its declared build sheet does not suit the
    /// loaded spool's material by the sheet table.
    SheetRefused {
        /// What the sheet check objected to, with what it compared.
        objection: SheetObjection,
    },
    /// A start was refused because its manifest declares no `sheet`. No
    /// override lets this through.
    SheetNotDeclared,
    /// A start was refused because the camera check its manifest names is not
    /// one recorded `aligned` on the sheet the manifest declares. No override
    /// lets this through: a start naming no check draws as it always did.
    CameraCheckRefused {
        /// The check the manifest names.
        camera_check: CameraCheckId,
        /// What is wrong with it.
        objection: CameraCheckObjection,
    },
    /// A close was refused because the print record has already ended.
    PrintAlreadyEnded,
    /// A close was refused because the printer shows a job of the record's
    /// file printing, paused or cancelling.
    PrintStillActive {
        /// The state the printer reported that job in.
        state: PrinterState,
    },
    /// A close was refused because an intervention for the print has neither
    /// expired nor been restored.
    InterventionStillActive {
        /// The intervention still standing.
        intervention_id: InterventionId,
    },
    /// A resume was refused because a recovery action was executed while the
    /// print was paused: the head moved, and `OctoPrint` restores no position
    /// on resume, so the rest of the layer would print at the wrong height.
    PrintNotResumable {
        /// The `recovery_executed` event that made it so.
        recovery_event_id: EventId,
    },
    /// A pause, a resume or an adjustment was refused because the printer is
    /// waiting at a change the print's G-code plans, for a person to finish it
    /// on the printer.
    #[schemars(transform = crate::gcode_index::null_is_sent)]
    PlannedChangeWaiting {
        /// The index of the change it is waiting at.
        change_index: u32,
        /// The first layer printed after it.
        layer: u32,
        /// That layer's height, in millimetres.
        z_mm: f64,
        /// The colour to load, as `#RRGGBB`; null when the file names none.
        color: Option<String>,
    },
    /// A pause or an adjustment was refused because the printer stopped the
    /// print by itself and waits at its own screen for a person.
    PrinterStopWaiting {
        /// The stop's `printer_stop_reached` event.
        stop_event_id: EventId,
        /// Why the printer stopped.
        cause: PrinterStopCause,
        /// When the stop was recorded.
        since: Timestamp,
    },
    /// A pause was refused because `OctoPrint` already says the job is pausing
    /// or paused: nothing was sent, whoever asked for the first one.
    PauseAlreadyPending,
    /// A resume was refused because the printer's own screen holds the print:
    /// it waits inside its own command, so a resume or a heat sent now would
    /// only queue behind it, and a person continues it there.
    ContinueAtPrinter {
        /// The stop's `printer_stop_reached` event.
        stop_event_id: EventId,
        /// What to do at the printer's screen, in order, for a person.
        message: String,
    },
    /// A resume was refused because `OctoPrint` is part-way into or out of a
    /// pause, and nothing was sent.
    PauseStateChanging {
        /// Which way it is changing.
        state: PauseTransition,
        /// What to wait for, for a person.
        message: String,
    },
    /// An operator's resume was refused because the printer stopped the print
    /// by itself and the resume does not carry the person's approval
    /// (`user_approved`).
    ResumeNotApproved {
        /// The stop's `printer_stop_reached` event.
        stop_event_id: EventId,
    },
    /// An operator's resume was refused because the nozzle is more than 5 °C
    /// below the target the print starts again with, under a pause the
    /// firmware is not known to hold itself: nothing warms it before the head
    /// moves, and nothing here heats a nozzle that may rest on the part.
    #[schemars(transform = crate::gcode_index::null_is_sent)]
    NozzleNotReady {
        /// What the nozzle reads, in degrees Celsius; null when it gave no
        /// reading.
        nozzle_c: Option<f64>,
        /// The target the print starts again with, in degrees Celsius; null
        /// when none is known.
        target_c: Option<f64>,
        /// Why, and what to do at the printer, in order, for a person.
        message: String,
    },
    /// A spool command could not be carried out.
    SpoolRefused {
        /// Why, in a form a client acts on without reading `message`.
        cause: SpoolRefusalCause,
        /// Why, in a sentence naming what to do instead, for a person.
        message: String,
    },
}

/// One field of a spool command, as the command names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum SpoolField {
    /// The operator's own label for the spool.
    Name,
    /// The material, such as `PLA`.
    Material,
    /// The filament's diameter, in millimetres.
    DiameterMm,
    /// The material's density, in grams per cubic centimetre.
    DensityGCm3,
    /// The net filament on the spool when full, in grams.
    InitialG,
    /// The filament on the spool now, in grams.
    RemainingG,
    /// The empty spool's own weight, in grams.
    TareG,
    /// A scale reading of the spool, in grams.
    GrossG,
}

/// Why the spool ledger refused a command, each cause carrying what a client
/// needs to choose the next valid request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    tag = "cause",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum SpoolRefusalCause {
    /// No spool was ever registered under this identifier.
    UnknownSpool {
        /// The identifier the command named.
        spool_id: SpoolId,
    },
    /// The spool is retired, and takes no further command.
    RetiredSpool {
        /// The retired spool.
        spool_id: SpoolId,
    },
    /// The spool named is already on the tool, and nothing is pending there or
    /// marked on it for a load to confirm.
    NothingToConfirm {
        /// The tool the spool is already on.
        tool: i64,
    },
    /// A figure the command gave is not one the field can hold: not a number,
    /// or out of the field's range.
    InvalidAdjustmentFigure {
        /// The field the figure was given for.
        field: SpoolField,
        /// The figure given; always a number, because a figure JSON cannot
        /// carry is refused as it would be written rather than written as
        /// `null`.
        #[serde(serialize_with = "a_number")]
        value: f64,
    },
    /// A scale reading was given for a spool with no tare, so it cannot be
    /// turned into a figure.
    TareRequired {
        /// The spool with no tare.
        spool_id: SpoolId,
    },
    /// The material has no known density, so the command needs one.
    DensityRequired {
        /// The spool, when the command was about one that exists; absent for
        /// a registration.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spool_id: Option<SpoolId>,
        /// The material, as given and trimmed.
        material: String,
    },
    /// A field the command needs was empty or absent.
    MissingField {
        /// The field; for a correction naming neither figure, `remaining_g`,
        /// which `gross_g` may stand in for.
        field: SpoolField,
    },
    /// The command gave fields only one of which it may carry.
    ConflictingFields {
        /// Every field given that conflicts, in the command's own order.
        fields: Vec<SpoolField>,
    },
    /// The command named a tool the printer cannot have.
    UnknownTool {
        /// The tool named.
        tool: i64,
    },
    /// The spool is loaded on no tool, so there is nothing to unload.
    NotLoaded {
        /// The spool.
        spool_id: SpoolId,
    },
    /// The ledger refused the write the command made, because the spools
    /// changed under it; reading them again shows how.
    LedgerRefused,
}

/// Write a figure as the number it is, refusing one JSON has no number for:
/// written as `null`, it would be a refusal no reader could read back.
// serde hands a `serialize_with` a reference to the field; suppressions.toml has the reason.
#[expect(clippy::trivially_copy_pass_by_ref)]
fn a_number<S: printobserver_types::serde::Serializer>(
    value: &f64,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use printobserver_types::serde::ser::Error as _;
    if value.is_finite() {
        serializer.serialize_f64(*value)
    } else {
        Err(S::Error::custom(format!(
            "the figure {value} has no number JSON can carry"
        )))
    }
}

/// The decision policy took on one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum PolicyDecision {
    /// The request may proceed.
    Accepted,
    /// The request may not, for this reason.
    Rejected(RejectionReason),
}
