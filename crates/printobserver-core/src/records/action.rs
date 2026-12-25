//! The closed vocabulary an actor may ask for, and the record of one request.
//!
//! [`PrintAction`] has no arbitrary-command variant, no G-code field and no
//! escape hatch, which is the whole point of the vocabulary being closed: it is
//! the reason an agent is allowed near a machine that can destroy itself. The
//! only free-form text any variant carries is the `reason` every action
//! carries, and the only caller-supplied text that reaches the printer's own
//! file API is a [`FileName`](printobserver_types::FileName), which validates itself.
//!
//! Filtration is deliberately not a variant: nobody has yet confirmed that the
//! target printer exposes filtration through `OctoPrint` at all, and an action
//! the machine cannot perform is one an agent can call that silently does
//! nothing.

use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::{EventId, FileName, PrintId, Timestamp};

use super::charge::PrintOutcome;
use super::ids::ActionId;
use super::manifest::JobManifest;
use super::policy::PolicyDecision;

/// Who asked for something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum Actor {
    /// The supervising agent, naming its session.
    Agent {
        /// The supervision session the agent is acting in.
        session_name: String,
    },
    /// A person.
    Operator,
    /// The supervisor itself.
    System,
}

impl Actor {
    /// The class this actor belongs to.
    #[must_use]
    pub const fn class(&self) -> ActorClass {
        match self {
            Self::Agent { .. } => ActorClass::Agent,
            Self::Operator => ActorClass::Operator,
            Self::System => ActorClass::System,
        }
    }
}

/// An actor class, which is what a safety envelope grants actions to.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(
    crate = "printobserver_types::serde",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ActorClass {
    /// The supervising agent.
    Agent,
    /// A person.
    Operator,
    /// The supervisor itself.
    System,
}

/// What an operator's acknowledgement of a failure event asks for next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum AcknowledgementDisposition {
    /// Carry on printing.
    Continue,
    /// Carry on printing, watched more closely.
    Watch,
    /// The print should stop. Recorded for whoever may cancel it: the
    /// acknowledgement itself asks nothing of the machine.
    Stop,
}

/// One action of the closed vocabulary, named without its payload.
///
/// This is what a safety envelope grants and what a policy rejection names; the
/// payload lives on [`PrintAction`] itself.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(
    crate = "printobserver_types::serde",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ActionKind {
    /// Pause the print.
    Pause,
    /// Resume the print.
    Resume,
    /// Cancel the print.
    Cancel,
    /// Start a print of a named file.
    StartPrint,
    /// Set the feedrate factor.
    SetFeedrateFactor,
    /// Set the flowrate factor.
    SetFlowrateFactor,
    /// Set a tool's target temperature.
    SetToolTargetC,
    /// Set the bed's target temperature.
    SetBedTargetC,
    /// Set the fan percentage.
    SetFanPercent,
    /// Send the chamber's standing target and fan mode again.
    RestoreChamber,
    /// Hold the chamber's fans at a percentage.
    SetChamberFan,
    /// Acknowledge a failure event.
    AcknowledgeFailure,
    /// Close a print record printobserver left open.
    ClosePrint,
    /// Keep one setting for a print, or release it: the operator's alone,
    /// whatever the envelope grants.
    HoldSetting,
    /// Register a spool.
    RegisterSpool,
    /// Load a spool onto a tool.
    LoadSpool,
    /// Unload a spool from its tool.
    UnloadSpool,
    /// Correct a spool's remaining figure.
    AdjustSpool,
    /// Retire a spool.
    RetireSpool,
}

/// The whole vocabulary an actor may ask for, and there is no other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    tag = "action",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum PrintAction {
    /// Pause the print.
    Pause {
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Resume the print.
    Resume {
        /// Whether a person approved this resume: they have looked at the
        /// printer and the part and chosen to carry on. Only an operator's
        /// asking counts. A resume while the printer has stopped itself is
        /// refused without it; every other resume reads it as nothing.
        // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(extend("x-two-valued-fact" = true))]
        user_approved: bool,
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Cancel the print.
    Cancel {
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Start a print of a named file, with a manifest.
    StartPrint {
        /// The file to print, validated as a name a file API can be asked for.
        file_name: FileName,
        /// The manifest this print is bounded by.
        manifest: JobManifest,
        /// Start despite an insufficient or unverified spool, or a file
        /// `OctoPrint` has not analysed; the start's own reason is the
        /// override's reason.
        // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        override_filament_check: bool,
        /// Start despite a file sliced for another material than the spool
        /// loaded on tool 0, or naming none; only an operator's asking counts,
        /// and the start's own reason is the override's reason.
        // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(extend("x-two-valued-fact" = true))]
        override_material_check: bool,
        /// Start despite a declared build sheet the sheet table does not allow
        /// the loaded spool's material on; only an operator's asking counts,
        /// and it never lets through a manifest that declares no sheet.
        // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[schemars(extend("x-two-valued-fact" = true))]
        override_sheet_check: bool,
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Set the feedrate factor, where one means one hundred percent.
    SetFeedrateFactor {
        /// The multiplier asked for.
        factor: f64,
        /// How long the change stands for, in whole seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_s: Option<i64>,
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Set the flowrate factor, where one means one hundred percent.
    SetFlowrateFactor {
        /// The multiplier asked for.
        factor: f64,
        /// How long the change stands for, in whole seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_s: Option<i64>,
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Set one tool's target temperature.
    SetToolTargetC {
        /// The tool, in the printer's own numbering.
        tool: i64,
        /// The target temperature asked for, in degrees Celsius.
        target_c: f64,
        /// How long the change stands for, in whole seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_s: Option<i64>,
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Set the bed's target temperature.
    SetBedTargetC {
        /// The target temperature asked for, in degrees Celsius.
        target_c: f64,
        /// How long the change stands for, in whole seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_s: Option<i64>,
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Set the part-cooling fan percentage.
    SetFanPercent {
        /// The percentage asked for.
        percent: f64,
        /// How long the change stands for, in whole seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_s: Option<i64>,
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Send the chamber's standing target and fan mode to the printer again:
    /// a person's own target and fan speed where one of theirs went through
    /// `OctoPrint` after the file's, and otherwise the file's own target with
    /// the fans handed back to the firmware. It takes no value: nothing it
    /// sends is one the asker chose.
    RestoreChamber {
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Hold the chamber's fans at a percentage. Bounded, it puts back the fan
    /// mode that stood before it when it expires.
    SetChamberFan {
        /// The percentage asked for.
        percent: f64,
        /// How long the change stands for, in whole seconds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_s: Option<i64>,
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Acknowledge a failure event, with a disposition.
    AcknowledgeFailure {
        /// The event being acknowledged.
        event_id: EventId,
        /// What to do next.
        disposition: AcknowledgementDisposition,
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
    /// Close a print record printobserver left open, with the outcome the
    /// operator judges it ended with. It asks nothing of the machine and
    /// charges no spool: the record's consumption was never seen to end.
    ClosePrint {
        /// How the print ended, in the operator's judgement.
        outcome: PrintOutcome,
        /// Why the actor is asking for this.
        reason: String,
        /// Who is asking.
        actor: Actor,
    },
}

impl PrintAction {
    /// Which action this is, without its payload.
    #[must_use]
    pub const fn kind(&self) -> ActionKind {
        match self {
            Self::Pause { .. } => ActionKind::Pause,
            Self::Resume { .. } => ActionKind::Resume,
            Self::Cancel { .. } => ActionKind::Cancel,
            Self::StartPrint { .. } => ActionKind::StartPrint,
            Self::SetFeedrateFactor { .. } => ActionKind::SetFeedrateFactor,
            Self::SetFlowrateFactor { .. } => ActionKind::SetFlowrateFactor,
            Self::SetToolTargetC { .. } => ActionKind::SetToolTargetC,
            Self::SetBedTargetC { .. } => ActionKind::SetBedTargetC,
            Self::SetFanPercent { .. } => ActionKind::SetFanPercent,
            Self::RestoreChamber { .. } => ActionKind::RestoreChamber,
            Self::SetChamberFan { .. } => ActionKind::SetChamberFan,
            Self::AcknowledgeFailure { .. } => ActionKind::AcknowledgeFailure,
            Self::ClosePrint { .. } => ActionKind::ClosePrint,
        }
    }

    /// Why the actor asked for this.
    #[must_use]
    pub fn reason(&self) -> &str {
        match self {
            Self::Pause { reason, .. }
            | Self::Resume { reason, .. }
            | Self::Cancel { reason, .. }
            | Self::StartPrint { reason, .. }
            | Self::SetFeedrateFactor { reason, .. }
            | Self::SetFlowrateFactor { reason, .. }
            | Self::SetToolTargetC { reason, .. }
            | Self::SetBedTargetC { reason, .. }
            | Self::SetFanPercent { reason, .. }
            | Self::RestoreChamber { reason, .. }
            | Self::SetChamberFan { reason, .. }
            | Self::AcknowledgeFailure { reason, .. }
            | Self::ClosePrint { reason, .. } => reason,
        }
    }

    /// Who asked for this.
    #[must_use]
    pub const fn actor(&self) -> &Actor {
        match self {
            Self::Pause { actor, .. }
            | Self::Resume { actor, .. }
            | Self::Cancel { actor, .. }
            | Self::StartPrint { actor, .. }
            | Self::SetFeedrateFactor { actor, .. }
            | Self::SetFlowrateFactor { actor, .. }
            | Self::SetToolTargetC { actor, .. }
            | Self::SetBedTargetC { actor, .. }
            | Self::SetFanPercent { actor, .. }
            | Self::RestoreChamber { actor, .. }
            | Self::SetChamberFan { actor, .. }
            | Self::AcknowledgeFailure { actor, .. }
            | Self::ClosePrint { actor, .. } => actor,
        }
    }
}

/// What happened when an accepted action reached the printer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ExecutionOutcome {
    /// The printer took it.
    Succeeded,
    /// The printer did not, for this reason.
    Failed {
        /// Why it failed.
        reason: String,
    },
}

/// One request an actor made, at the instant it made it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct ActionRequest {
    /// What was asked for.
    pub action: PrintAction,
    /// Who asked.
    pub actor: Actor,
    /// When they asked.
    pub requested_at: Timestamp,
}

/// One request, the decision taken on it, and what became of it.
///
/// `executed_at` and `outcome` are both optional and are absent together: a
/// record is written when the decision is taken, which is before — and, for a
/// rejected request, instead of — anything reaching the printer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct ActionRecord {
    /// This record's identifier, minted by the store.
    pub id: ActionId,
    /// The print this request was made against.
    pub print_id: PrintId,
    /// The request itself.
    pub request: ActionRequest,
    /// The decision policy took on it.
    pub decision: PolicyDecision,
    /// When it reached the printer, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executed_at: Option<Timestamp>,
    /// What the printer made of it, if it reached the printer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<ExecutionOutcome>,
}
