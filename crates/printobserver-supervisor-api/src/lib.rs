//! `printobserver-supervisor-api`.
//!
//! Owns: the port the supervising agent is reached through — the trait for
//! running one supervision turn and for closing a session, the two shapes those
//! methods carry, that port's own error type, the assessment vocabulary a turn
//! answers with ([`assessment`]), which image a check was shown and why
//! ([`image`]), what the server measured on its frame ([`finding`]), the session a turn opens or continues
//! ([`session`]), the credential each run of a turn is issued ([`access`]),
//! and the two event kinds a session's opening and closing are written down
//! under.
//!
//! May depend on: `printobserver-types` only. A port that named an
//! implementation would stop being a port.
//!
//! # Opening a session is not a call of its own
//!
//! Opening or continuing is [`SupervisorPort::run_turn`]'s own doing, and the
//! [`SessionPhase`] it answers is what says which happened. A separate open
//! call would let a caller open a session it then never took a turn in.
//!
//! # Why the methods answer a boxed future
//!
//! Every method is asynchronous, and the trait is dyn-compatible and shareable
//! across threads, because the supervision core holds every port behind
//! `Arc<dyn Port>`. An `async fn` in a trait is not dyn-compatible, so each
//! method answers a [`BoxFuture`] instead.

pub mod access;
pub mod assessment;
pub mod finding;
pub mod image;
pub mod session;

use core::future::Future;
use core::pin::Pin;
use std::path::PathBuf;
use std::sync::Arc;

use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::{EventPayload, EventRecord, PrintId, PrinterState, Timestamp};

pub use access::{CREDENTIAL_ENV, SERVER_ENV, TurnAccess, TurnPass, TurnSession};
pub use assessment::{AgentAssessment, Confidence, Disposition};
pub use finding::{MeasuredFinding, MeasuredFindingKind, NOT_CONFIRMED};
pub use image::{ImageFallback, ImageKind, WholeFrameReasonCode};
pub use session::{SessionPhase, SupervisionSession};

/// A future this port's methods answer with, in the one shape a trait object
/// can carry.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What one supervision turn is asked to consider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct TurnRequest {
    /// The print the turn is about.
    pub print_id: PrintId,
    /// The event that prompted the turn.
    pub event: EventRecord,
    /// The absolute path of the image to look at, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_path: Option<PathBuf>,
    /// The command the turn runs to read the print's context.
    pub context_command: String,
    /// The print's context as the context command answered it when the turn
    /// began, its events cut to those since the agent last answered: what the
    /// turn decides from without running a command. Absent when no context
    /// could be read.
    ///
    /// A document rather than the context's own type, because that type is the
    /// supervision core's, which this port may not depend on: the core builds
    /// it from its own context answer and nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<
        printobserver_types::serde_json::Map<String, printobserver_types::serde_json::Value>,
    >,
    /// What the supervisor knew about the moment the turn began.
    #[serde(default)]
    pub situation: TurnSituation,
}

/// What the supervisor knew about the moment one turn began, beside its event.
///
/// Facts rather than instructions: whether the print is paused, and whether
/// the detector paused it itself, are exactly what decides whether an agent's
/// adjustment would be applied to a moving print or held until it moves again.
/// Every field is written out, a fact nobody knows as `null`, so that the
/// prompt it fills has one shape whatever was known.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct TurnSituation {
    /// What the server measured on the frame of this turn's image that says
    /// the print is not going as planned, written first so it is read before
    /// anything else; absent when no measurement found such a thing, and at
    /// the printer's own stop, whose frame shows the bed lowered off the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured_finding: Option<MeasuredFinding>,
    /// The printer's state when the turn began, in the printer contract's own
    /// vocabulary — a state it does not name as `{"unknown": "<the printer's
    /// word>"}` — null when the printer could not be read.
    #[serde(default)]
    pub printer_state: Option<PrinterState>,
    /// Whether the detector only warned, null when the event is not one of its
    /// detections.
    #[serde(default)]
    pub detector_warned: Option<bool>,
    /// Whether the detector paused the print itself, null when the event is
    /// not one of its detections.
    #[serde(default)]
    pub detector_paused_the_print: Option<bool>,
    /// Events for this print that arrived while its previous turn was running
    /// and that turn never took, oldest first. The turn's own event is the
    /// newest of them, and is not repeated here.
    #[serde(default)]
    pub arrived_while_busy: Vec<EventRecord>,
    /// What the printer watch noticed that prompted this turn — how the print
    /// ended, what the printer did on its own after it, that the camera gave
    /// no usable frame, that the failure detector stopped answering — in
    /// words beginning with the event's kind; null when the turn was prompted
    /// by anything else.
    #[serde(default)]
    pub noticed: Option<String>,
    /// When the frame an alert brought was captured, which its source says or the
    /// moment it answered; absent when the event says so itself or has no frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_captured_at: Option<Timestamp>,
    /// What the image attached to the prompt is, and why it is that one, in
    /// one line; absent when no image is attached or what made it says
    /// nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Which image is attached to the prompt; absent when none is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_kind: Option<ImageKind>,
    /// Why the attached image is the whole frame; absent for the three-panel
    /// image, when no image is attached, when what made it gave no reason, or
    /// when an earlier check of the print was handed the same reason, which
    /// the image line then says was told already.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_fallback: Option<ImageFallback>,
}

impl Sample for TurnSituation {
    fn sample_full() -> Self {
        Self {
            measured_finding: Some(MeasuredFinding::sample_full()),
            printer_state: Some(PrinterState::Paused),
            detector_warned: Some(false),
            detector_paused_the_print: Some(true),
            arrived_while_busy: vec![EventRecord::sample_full()],
            noticed: Some(
                "print_ended: the print ended interrupted, the printer reporting Offline \
                 (the print reached Offline)"
                    .to_owned(),
            ),
            frame_captured_at: Some(Timestamp::sample_full()),
            image: Some(
                "the three-panel check image: this layer's planned toolpath on the frame, \
                 a close-up of the part being printed, and the previous check's frame"
                    .to_owned(),
            ),
            image_kind: Some(ImageKind::WholeFrame),
            image_fallback: Some(ImageFallback::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self::default()
    }
}

/// What one supervision turn answered with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct TurnOutcome {
    /// The session the turn ran in.
    pub session: SupervisionSession,
    /// Whether this turn opened that session or continued it.
    pub phase: SessionPhase,
    /// The agent's written record of the turn.
    pub assessment: AgentAssessment,
}

/// A supervision session was opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SupervisionSessionOpenedPayload {
    /// The session's own name in the harness.
    pub session_name: String,
    /// The identity the harness ran it under.
    pub harness_identity: String,
}

impl EventPayload for SupervisionSessionOpenedPayload {
    const KIND: &'static str = "supervision_session_opened";
}

impl Sample for SupervisionSessionOpenedPayload {
    fn sample_full() -> Self {
        Self {
            session_name: "print-0191f0a0".to_owned(),
            harness_identity: "printobserver-supervisor".to_owned(),
        }
    }
}

/// A supervision session was closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SupervisionSessionClosedPayload {
    /// The session's own name in the harness.
    pub session_name: String,
    /// Why it was closed.
    pub close_reason: String,
}

impl EventPayload for SupervisionSessionClosedPayload {
    const KIND: &'static str = "supervision_session_closed";
}

impl Sample for SupervisionSessionClosedPayload {
    fn sample_full() -> Self {
        Self {
            session_name: "print-0191f0a0".to_owned(),
            close_reason: "the print ended".to_owned(),
        }
    }
}

/// Why a supervision turn did not produce an assessment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisorError {
    /// The agent answered something that failed validation.
    InvalidAnswer {
        /// What was wrong with the answer.
        detail: String,
    },
    /// The harness refused the identity the turn ran under.
    IdentityRefused {
        /// What the harness said about it.
        detail: String,
    },
    /// The harness could not be reached, or would not run a turn.
    Unavailable {
        /// What went wrong.
        detail: String,
    },
    /// The turn took too long.
    TimedOut,
}

impl core::fmt::Display for SupervisorError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidAnswer { detail } => {
                write!(formatter, "the agent's answer failed validation: {detail}")
            }
            Self::IdentityRefused { detail } => {
                write!(formatter, "the harness refused the identity: {detail}")
            }
            Self::Unavailable { detail } => {
                write!(formatter, "the harness is unavailable: {detail}")
            }
            Self::TimedOut => formatter.write_str("the turn took too long"),
        }
    }
}

impl core::error::Error for SupervisorError {}

/// The port the supervising agent is reached through.
///
/// Every method is asynchronous, the trait is dyn-compatible, and it is
/// shareable across threads, because the supervision core holds it behind
/// `Arc<dyn SupervisorPort>`.
pub trait SupervisorPort: Send + Sync {
    /// Run one supervision turn, opening the session if it is not open.
    ///
    /// `access` issues each run of the turn the credential it authenticates
    /// to the server with; see [`access`].
    fn run_turn(
        &self,
        request: TurnRequest,
        access: Arc<dyn TurnAccess>,
    ) -> BoxFuture<'_, Result<TurnOutcome, SupervisorError>>;

    /// Close the session watching one print.
    fn close_session(
        &self,
        print_id: PrintId,
        close_reason: String,
    ) -> BoxFuture<'_, Result<(), SupervisorError>>;

    /// Answer once no idle work of this port on one print's session is under
    /// way: at once when there is none, and otherwise when it ends.
    ///
    /// What the periodic observation awaits before it claims the print, so a
    /// scheduled check does not cancel a compaction of the session it is about
    /// to continue; every other event's turn starts at once. A port does all
    /// its work inside a turn unless it says otherwise, which is why this
    /// answers at once by default.
    ///
    /// # Errors
    ///
    /// None this default answers; a port whose wait could not be taken answers
    /// [`SupervisorError::Unavailable`], and the check runs regardless.
    fn idle_work_ended(&self, print_id: PrintId) -> BoxFuture<'_, Result<(), SupervisorError>> {
        let _ = print_id;
        Box::pin(core::future::ready(Ok(())))
    }

    /// Run one turn that is no supervision turn: `prompt` alone, in no
    /// session, bounded by `timeout`, through the harness every supervision
    /// turn runs on — and answer what the agent replied.
    ///
    /// What proves the harness can run a turn right now, exactly as this port
    /// runs one, without touching any print's conversation.
    ///
    /// # Errors
    ///
    /// [`SupervisorError::IdentityRefused`] when the harness refused the
    /// sign-in it ran under, [`SupervisorError::TimedOut`] when no reply came
    /// inside `timeout`, and [`SupervisorError::Unavailable`] when the turn did
    /// not run — which this default answers, for a port that runs no such
    /// turn.
    fn readiness_turn(
        &self,
        prompt: String,
        timeout: core::time::Duration,
    ) -> BoxFuture<'_, Result<String, SupervisorError>> {
        let _ = (prompt, timeout);
        Box::pin(core::future::ready(Err(SupervisorError::Unavailable {
            detail: "this supervisor port runs no readiness turn".to_owned(),
        })))
    }
}
