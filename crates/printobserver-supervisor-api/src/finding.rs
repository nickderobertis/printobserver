//! What the server measured on a check's frame that decides the matter.
//!
//! Two measurements are made on a check's frame against an earlier check's:
//! whether the parts this layer lays have risen as planned, and whether this
//! layer's walls lie on bare sheet where the part was. Either, when it speaks,
//! is a measurement rather than a judgement by eye, so a turn is handed it
//! first and apart from the image's note, and an answer that carries on past it
//! without a pause or cancel carried out, or an escalation, is not taken. The
//! one exception is a part measured as moved on one frame that no second frame
//! could confirm ([`NOT_CONFIRMED`]), which the picture decides.

use printobserver_types::Timestamp;
use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};

/// Which measurement spoke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum MeasuredFindingKind {
    /// The parts this layer lays sit where an earlier check's frame lower in
    /// the plan had them, carried down with the bed: nothing has been laid on
    /// them since.
    StoppedGrowing,
    /// This layer's walls in view lie on bare sheet where the previous check's
    /// frame had the part: the part is off its walls and its place is empty.
    PartMoved,
}

/// One measurement on a check's frame that found the print is not going as
/// planned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct MeasuredFinding {
    /// Which measurement spoke.
    pub kind: MeasuredFindingKind,
    /// When the earlier check frame this one was measured against was
    /// captured.
    pub measured_against: Timestamp,
    /// What was measured, against which frame, and that the eye does not
    /// overrule it, in one sentence for the agent and a person.
    pub says: String,
}

/// The words a finding made on one frame alone carries, when no second frame
/// could be measured to confirm it.
///
/// A finding is one record whichever it is: these words are what tell the two
/// apart, for the turn and for what holds its answer.
pub const NOT_CONFIRMED: &str = "measured once and not confirmed";

impl MeasuredFinding {
    /// Whether the finding decides the matter. One [`NOT_CONFIRMED`] asks for
    /// the picture to be looked at again and judged, so no answer is held to
    /// it.
    #[must_use]
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    pub fn confirmed(&self) -> bool {
        self.kind != MeasuredFindingKind::PartMoved || !self.says.contains(NOT_CONFIRMED)
    }
}

impl MeasuredFindingKind {
    /// The finding in a few words, as a refusal names it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::StoppedGrowing => "the parts have stopped growing",
            Self::PartMoved => "the part has moved off its place",
        }
    }
}

impl Sample for MeasuredFindingKind {
    fn sample_full() -> Self {
        Self::StoppedGrowing
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::PartMoved]
    }
}

impl Sample for MeasuredFinding {
    fn sample_full() -> Self {
        Self {
            kind: MeasuredFindingKind::StoppedGrowing,
            measured_against: Timestamp::sample_full(),
            says: "measured by the server on this check's frame against the check frame \
                   captured 2026-09-28T09:15:00Z, 5.0 mm lower in the plan: the parts this \
                   layer lays have not risen as planned"
                .to_owned(),
        }
    }
}
