//! One rule for speed and temperature: when the speed is set through
//! printobserver, by anyone, the nozzle follows it by material.
//!
//! Slowing a print with the nozzle left at the file's target makes it ooze:
//! the same heat goes into less plastic moving more slowly. So every feedrate
//! change that goes through the one chokepoint
//! ([`Supervisor::issue_decided_action`]) brings the nozzle with it, by this
//! module's table and by nothing else — printobserver owns the rule, and
//! nothing else holds a copy of it.
//!
//! # The table
//!
//! [`nozzle_for_speed`] is the one function of material, speed and the file's
//! nozzle target. For PETG, below the file's target: nothing at 90% speed and
//! above, falling in a straight line to 5 °C at 80%, then in a straight line to
//! 10 °C at 60%, and 10 °C below that; rounded to a whole degree. A material
//! with no entry is not followed and no figure is invented for it. The material
//! is the one the start's material check read off the spool loaded on tool 0;
//! a print started outside printobserver has none.
//!
//! # Whose target stands
//!
//! The file's target is the one in force where the print is now
//! ([`crate::gcode_index::GcodeIndex::nozzle_at`]). The latest target set
//! through printobserver on tool 0 since the file last set one decides whose
//! the nozzle is:
//!
//! * **a person's** (an operator's) is left alone, and every speed change while
//!   it stands is recorded [`NozzleFollowOutcome::LeftToPerson`];
//! * **the agent's**, still standing, is never raised by a speed change: the
//!   nozzle goes to the lower of it and the rule's figure;
//! * otherwise the nozzle is the **file's**, at the rule's figure.
//!
//! A nozzle target the operator keeps for the print ([`crate::holds`]) follows
//! no speed at all until they release it.
//!
//! A target the file sets while a slow-down stands moves the figure, once the
//! print reaches its line and not before ([`Supervisor::follow_file_nozzle`]).
//! A bounded agent target that expires goes to the rule's figure for the speed
//! in force rather than to the value it replaced.
//!
//! # Order, and the bounded wait
//!
//! A speed rise that needs a hotter nozzle sends the nozzle first, and the
//! speed only once the nozzle reads within [`NOZZLE_WITHIN_C`] of its new
//! target. When it has not got there after [`NOZZLE_HEAT_WAIT`] the speed is
//! not sent, the nozzle is put back to the target it had, and the action is
//! recorded as failed with that wait as its reason. A slow-down sends the speed
//! first, then the nozzle.
//!
//! # What is recorded
//!
//! Each speed change that moves the nozzle, and each the rule declines to
//! follow, writes one [`NozzleFollowedSpeedPayload`]; one that leaves the
//! nozzle where the rule already has it writes none. The action's answer
//! carries the same sentence ([`NozzleAnswer`]), and says so when the nozzle
//! stays. A speed sent to the printer as a raw `M220` through `OctoPrint` does
//! not pass through this rule: it is noticed on the host's terminal and
//! recorded [`NozzleFollowOutcome::NotFollowed`]. A speed set on the printer's
//! own screen is not visible here at all.

use core::time::Duration;
use std::collections::BTreeMap;
use std::sync::{MutexGuard, PoisonError};

use printobserver_printer_api::{PrinterError, PrinterSnapshot, PrinterState};
use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::{EventBody, EventPayload, PrintId, Range};

use crate::error::CoreError;
use crate::gcode_index::SetInFile;
use crate::records::{
    Actor, ActorClass, EffectiveBounds, InterventionId, MaterialObjection, MaterialResult,
    PrintAction, SafetyEnvelope,
};
use crate::supervisor::Supervisor;
use printobserver_printer_api::Adjustable;

/// How long a speed rise waits for the nozzle to heat before the speed is
/// sent: past it, the speed is not raised and the action is recorded failed.
pub const NOZZLE_HEAT_WAIT: Duration = Duration::from_secs(120);

/// How close to its new target the nozzle reads before a speed rise is sent,
/// in degrees Celsius.
pub const NOZZLE_WITHIN_C: f64 = 5.0;

/// How often the nozzle is read while a speed rise waits on it, on the host's
/// own clock.
const HEAT_POLL: Duration = Duration::from_millis(500);

/// How long a speed this supervisor sent is waited for on the host's terminal,
/// so that its own `M220` is not taken for somebody else's.
///
/// A wait for something a real socket delivers, so it is measured on the
/// host's own clock rather than the one supervision is driven by: a bounded
/// slow-down's minute passing is no reason to read its own line as anybody
/// else's.
const OWN_SPEED_SEEN_FOR: Duration = Duration::from_secs(30);

/// The tool the rule follows: the one the file's targets are read for.
const TOOL: i64 = 0;

/// One material's drop below the file's nozzle target, by speed: each point a
/// feedrate factor and the drop at it, in degrees Celsius, fastest first. Above
/// the first point there is no drop; below the last, the last point's drop;
/// between two, a straight line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeedHeatEntry {
    /// The material, as a spool's registration names it.
    pub material: &'static str,
    /// The points, fastest first.
    pub points: &'static [(f64, f64)],
}

/// The whole table: PETG is the only entry.
pub const SPEED_HEAT_TABLE: [SpeedHeatEntry; 1] = [SpeedHeatEntry {
    material: "PETG",
    points: &[(0.9, 0.0), (0.8, 5.0), (0.6, 10.0)],
}];

/// How far below the file's target the nozzle goes at one speed for one
/// material, in degrees Celsius; nothing for a material with no entry.
#[must_use]
pub fn nozzle_drop_c(material: &str, factor: f64) -> Option<f64> {
    let entry = SPEED_HEAT_TABLE
        .iter()
        .find(|entry| entry.material.eq_ignore_ascii_case(material.trim()))?;
    let (first, rest) = entry.points.split_first()?;
    if factor >= first.0 {
        return Some(first.1);
    }
    let mut above = *first;
    for point in rest {
        if factor >= point.0 {
            let share = (above.0 - factor) / (above.0 - point.0);
            return Some(share.mul_add(point.1 - above.1, above.1));
        }
        above = *point;
    }
    Some(above.1)
}

/// The nozzle target the rule gives one material at one speed, under a file
/// that sets `file_target_c` where the print is: rounded to a whole degree, and
/// never below zero. Nothing for a material with no entry.
#[must_use]
pub fn nozzle_for_speed(material: &str, factor: f64, file_target_c: f64) -> Option<f64> {
    let drop = nozzle_drop_c(material, factor)?;
    Some((file_target_c - drop).round().max(0.0))
}

/// What became of the nozzle when the speed changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum NozzleFollowOutcome {
    /// The nozzle went down with the speed.
    Lowered,
    /// The nozzle came back up with the speed.
    Returned,
    /// The print's material has no entry in the table, or is not known, so
    /// the nozzle was not changed.
    NoEntry,
    /// A person set the nozzle's target themselves, or keeps it for the
    /// print, and it was left alone.
    LeftToPerson,
    /// The speed was set outside printobserver, so the rule never saw it and
    /// the nozzle stayed at its old target.
    NotFollowed,
}

/// The nozzle followed a speed change, or did not, and why.
///
/// Written once for each speed change that moved the nozzle and each the rule
/// declined to follow; a change that left the nozzle where the rule already had
/// it writes none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct NozzleFollowedSpeedPayload {
    /// The speed set, one meaning one hundred percent.
    pub feedrate_factor: f64,
    /// The print's material, as its start's material check read it; absent
    /// when the print has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// The nozzle's target before, in degrees Celsius, when it was known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_c: Option<f64>,
    /// The nozzle's target after, in degrees Celsius, when it was known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_c: Option<f64>,
    /// What became of the nozzle.
    pub outcome: NozzleFollowOutcome,
    /// What happened, in one plain sentence for a person.
    pub message: String,
}

impl EventPayload for NozzleFollowedSpeedPayload {
    const KIND: &'static str = "nozzle_followed_speed";
}

impl Sample for NozzleFollowedSpeedPayload {
    fn sample_full() -> Self {
        Self {
            feedrate_factor: 0.8,
            material: Some("PETG".to_owned()),
            from_c: Some(250.0),
            to_c: Some(245.0),
            outcome: NozzleFollowOutcome::Lowered,
            message: "Speed went to 80% on this PETG print, so the nozzle went from 250 C to \
                      245 C."
                .to_owned(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            feedrate_factor: 0.8,
            material: None,
            from_c: None,
            to_c: None,
            outcome: NozzleFollowOutcome::NoEntry,
            message: "Speed went to 80%, and the nozzle was not changed: this print's \
                      material is not known, because it was not started through printobserver."
                .to_owned(),
        }
    }
}

/// What the answer to a speed change says of the nozzle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct NozzleAnswer {
    /// What became of the nozzle, as its `nozzle_followed_speed` records it;
    /// absent when the nozzle stays where the rule already had it, which
    /// writes no record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<NozzleFollowOutcome>,
    /// The nozzle's target the speed change left standing, in degrees
    /// Celsius, when it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_c: Option<f64>,
    /// What happened to the nozzle, in one plain sentence for a person.
    pub message: String,
}

impl Sample for NozzleAnswer {
    fn sample_full() -> Self {
        let followed = NozzleFollowedSpeedPayload::sample_full();
        Self {
            outcome: Some(followed.outcome),
            target_c: followed.to_c,
            message: followed.message,
        }
    }

    fn sample_minimal() -> Self {
        Self {
            outcome: None,
            target_c: None,
            message: "Speed went to 95% on this PETG print; the nozzle stays at 250 C, the \
                      file's own target, because no drop applies at 90% speed or more."
                .to_owned(),
        }
    }
}

/// Whose nozzle target stands on tool 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Owner {
    /// The file's, followed by the rule.
    File,
    /// A lower target the agent set, still standing.
    Agent(f64),
    /// A target a person set themselves.
    Person(f64),
}

/// What the rule does with the nozzle for one speed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Step {
    /// Send the nozzle to this target.
    Move {
        /// The target.
        to_c: f64,
    },
    /// Leave it where the rule already has it.
    Stay {
        /// Where it stays.
        at_c: f64,
        /// Whether a lower target the agent set is what holds it there.
        agents: bool,
    },
    /// The material has no entry, or is not known.
    NoEntry,
    /// A person's target stands.
    LeftToPerson {
        /// That target.
        at_c: f64,
    },
    /// The operator keeps the nozzle's target ([`crate::holds`]).
    Held,
    /// The file's target where the print is could not be read.
    Unknown,
}

/// The rule's answer for one speed on one print.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plan {
    /// The speed.
    pub(crate) factor: f64,
    /// The print's material, when its start checked one.
    pub(crate) material: Option<String>,
    /// The nozzle's target now, as the printer reports it.
    pub(crate) from_c: Option<f64>,
    /// What to do.
    pub(crate) step: Step,
}

impl Plan {
    /// The nozzle target this plan sends, and whether it heats the nozzle:
    /// nothing when it sends none.
    pub(crate) fn sends(&self) -> Option<(f64, bool)> {
        match self.step {
            Step::Move { to_c } => Some((to_c, self.from_c.is_none_or(|from| to_c > from))),
            _ => None,
        }
    }

    /// The speed as a person reads it.
    fn percent(&self) -> String {
        format!("{:.0}%", self.factor * 100.0)
    }

    /// The material as a sentence names it.
    fn on_print(&self) -> String {
        self.material.as_deref().map_or_else(
            || "on this print".to_owned(),
            |name| format!("on this {name} print"),
        )
    }

    /// The record and the answer, once the speed went out.
    pub(crate) fn settled(&self) -> (Option<NozzleFollowedSpeedPayload>, NozzleAnswer) {
        let (outcome, target_c, message) = self.said();
        let record = outcome.map(|outcome| NozzleFollowedSpeedPayload {
            feedrate_factor: self.factor,
            material: self.material.clone(),
            from_c: self.from_c,
            to_c: target_c,
            outcome,
            message: message.clone(),
        });
        (
            record,
            NozzleAnswer {
                outcome,
                target_c,
                message,
            },
        )
    }

    /// What became of the nozzle, the target left standing, and the sentence
    /// saying so.
    fn said(&self) -> (Option<NozzleFollowOutcome>, Option<f64>, String) {
        let speed = self.percent();
        let on = self.on_print();
        let from = self.from_c;
        match self.step {
            Step::Move { to_c } => {
                let went = went_to(from, to_c);
                let outcome = if from.is_some_and(|from| to_c < from) {
                    NozzleFollowOutcome::Lowered
                } else {
                    NozzleFollowOutcome::Returned
                };
                (
                    Some(outcome),
                    Some(to_c),
                    format!("Speed went to {speed} {on}, so {went}."),
                )
            }
            Step::Stay { at_c, agents: true } => (
                None,
                Some(at_c),
                format!(
                    "Speed went to {speed} {on}; the nozzle stays at {}, the lower target the \
                     agent set, which a speed change never raises.",
                    degrees(at_c)
                ),
            ),
            Step::Stay {
                at_c,
                agents: false,
            } => (
                None,
                Some(at_c),
                format!(
                    "Speed went to {speed} {on}; the nozzle stays at {}, where the speed rule \
                     already has it.",
                    degrees(at_c)
                ),
            ),
            Step::NoEntry => {
                let why = self.material.as_deref().map_or_else(
                    || {
                        "this print's material is not known, because its start was not \
                         checked through printobserver"
                            .to_owned()
                    },
                    |name| format!("printobserver's speed rule has no entry for {name}"),
                );
                (
                    Some(NozzleFollowOutcome::NoEntry),
                    from,
                    format!(
                        "Speed went to {speed} {on}, and the nozzle {}: {why}.",
                        stays_at(from)
                    ),
                )
            }
            Step::LeftToPerson { at_c } => (
                Some(NozzleFollowOutcome::LeftToPerson),
                Some(at_c),
                format!(
                    "Speed went to {speed} {on}, and the nozzle stays at {}, the target a \
                     person set, until a person or the file sets another.",
                    degrees(at_c)
                ),
            ),
            Step::Held => (
                Some(NozzleFollowOutcome::LeftToPerson),
                from,
                format!(
                    "Speed went to {speed} {on}, and the nozzle {}: the operator holds it for \
                     this print, and it follows no speed until they release it.",
                    stays_at(from)
                ),
            ),
            Step::Unknown => (
                None,
                from,
                format!(
                    "Speed went to {speed} {on}, and the nozzle {}: the file's own target where \
                     the print is could not be read.",
                    stays_at(from)
                ),
            ),
        }
    }
}

/// Where the nozzle went, from its earlier target when that is known.
fn went_to(from: Option<f64>, to_c: f64) -> String {
    let to = degrees(to_c);
    match from {
        None => format!("the nozzle went to {to}"),
        Some(from) if to_c < from => format!("the nozzle went from {} to {to}", degrees(from)),
        Some(from) => format!("the nozzle went back from {} to {to}", degrees(from)),
    }
}

/// A temperature as a sentence gives it.
fn degrees(celsius: f64) -> String {
    format!("{celsius:.0} C")
}

/// That the nozzle stays, at its target when it is known.
fn stays_at(from: Option<f64>) -> String {
    from.map_or_else(
        || "was not changed".to_owned(),
        |from| format!("stays at {}", degrees(from)),
    )
}

/// The sentence a speed rise that waited out [`NOZZLE_HEAT_WAIT`] fails with.
pub(crate) fn heat_wait_failure(plan: &Plan, to_c: f64, read_c: Option<f64>) -> String {
    let read = read_c.map_or_else(
        || "the nozzle gave no reading".to_owned(),
        |read| format!("the nozzle read {}", degrees(read)),
    );
    format!(
        "{read}, short of {} within the {} s wait for it to heat to {}, so {} speed was not \
         sent and the nozzle went back to its old target",
        degrees(to_c - NOZZLE_WITHIN_C),
        NOZZLE_HEAT_WAIT.as_secs(),
        degrees(to_c),
        plan.percent()
    )
}

/// What the rule remembers between reads of each print.
#[derive(Debug, Default)]
pub(crate) struct NozzleWatch {
    /// The speed in force through this program on each print.
    speeds: BTreeMap<PrintId, f64>,
    /// Where the file's nozzle target the rule last followed was set, on each
    /// print.
    followed_mark: BTreeMap<PrintId, u64>,
    /// The speeds, in whole percent, this supervisor sent and has not yet seen
    /// go out on the host's terminal, each with when, on the host's own clock,
    /// it stops waiting.
    own_speeds: Vec<(i64, std::time::Instant)>,
}

/// The material a start's check read off the spool on tool 0.
fn material_checked(result: &MaterialResult) -> Option<String> {
    let loaded = match result {
        MaterialResult::Passed(compared) => &compared.loaded,
        MaterialResult::Unchecked => return None,
        MaterialResult::Refused { objection }
        | MaterialResult::Overridden { objection }
        | MaterialResult::Warned { objection } => match objection {
            MaterialObjection::Mismatch(compared) => &compared.loaded,
            MaterialObjection::Undeclared(uncompared) => &uncompared.loaded,
            MaterialObjection::Unread { loaded, .. } => loaded,
        },
    };
    Some(loaded.to_string())
}

/// The agent's bounds: the envelope's, held to the agent's correction limits.
///
/// Its feedrate is never below the configured floor, and tool 0's nozzle never
/// above the file's own target where the print is nor further below it than
/// the configured limit; with no file target known, the agent may set no nozzle
/// target at all, and no other tool's either, since the file is read for tool 0
/// alone.
#[must_use]
pub fn agent_bounds(
    effective: &EffectiveBounds,
    envelope: &SafetyEnvelope,
    file_nozzle_c: Option<f64>,
) -> EffectiveBounds {
    let limits = envelope.agent_correction();
    let mut allowed = BTreeMap::new();
    for (adjustable, range) in &effective.allowed {
        let held = match adjustable {
            Adjustable::Feedrate => Some(Range::new(range.min.max(limits.feedrate_min), range.max)),
            Adjustable::ToolTarget { tool: TOOL } => file_nozzle_c.map(|file| {
                Range::new(
                    range.min.max(file - limits.nozzle_below_file_c),
                    range.max.min(file),
                )
            }),
            Adjustable::ToolTarget { .. } => None,
            _ => Some(*range),
        };
        if let Some(held) = held {
            allowed.insert(*adjustable, held);
        }
    }
    EffectiveBounds { allowed }
}

impl Supervisor {
    /// The rule's memory, held for one read or write.
    fn nozzle_watch(&self) -> MutexGuard<'_, NozzleWatch> {
        self.nozzle_follow
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The material the print's start checked, when it checked one.
    pub(crate) async fn print_material(
        &self,
        print_id: PrintId,
    ) -> Result<Option<String>, CoreError> {
        Ok(self
            .print_started_of(print_id)
            .await?
            .and_then(|started| started.preflight)
            .and_then(|preflight| preflight.material)
            .as_ref()
            .and_then(material_checked))
    }

    /// The nozzle target the print's file sets where the print is now, read
    /// from the job's file position; nothing when the job is not this print's
    /// file, reports no position, or the file has not been indexed.
    ///
    /// With `build`, an index not yet built is built first, which reads the
    /// whole file; without it, a print with no index has no target here.
    pub(crate) async fn file_nozzle_now(
        &self,
        print_id: PrintId,
        build: bool,
    ) -> Option<SetInFile> {
        let print = self.stores().prints.print(print_id).await.ok()??;
        let job = self.read_job().await.ok()?;
        let position = job
            .file_position_bytes
            .filter(|_| job.file_name.is_some() && job.file_name == print.file_name)?;
        let index = if build {
            self.print_gcode_index(print_id).await?
        } else {
            self.gcode_indexes().built(print_id)?
        };
        index.nozzle_at(position)
    }

    /// The part-cooling fan speed the print's file sets where the print is
    /// now, in percent, read as [`Self::file_nozzle_now`] reads the nozzle's
    /// target, from an index already built.
    pub(crate) async fn file_fan_now(&self, print_id: PrintId) -> Option<f64> {
        let print = self.stores().prints.print(print_id).await.ok()??;
        let job = self.read_job().await.ok()?;
        let position = job
            .file_position_bytes
            .filter(|_| job.file_name.is_some() && job.file_name == print.file_name)?;
        self.gcode_indexes()
            .built(print_id)?
            .fan_at(position)
            .map(|set| set.value)
    }

    /// The bounds the agent's request is decided by: the print's, held to the
    /// agent's correction limits at the file's target where the print is now.
    pub(crate) async fn agent_bounds_for(
        &self,
        print_id: PrintId,
        effective: &EffectiveBounds,
    ) -> EffectiveBounds {
        let file = self
            .file_nozzle_now(print_id, true)
            .await
            .map(|set| set.value);
        agent_bounds(effective, &self.config().envelope, file)
    }

    /// The bounds the agent reads in its context: the print's, held to the
    /// agent's correction limits at the file's target where the context found
    /// the job, read off the print's index when it is built.
    pub(crate) fn agent_bounds_of(
        &self,
        context: &crate::context::PrintContext,
    ) -> EffectiveBounds {
        let file = context
            .job
            .as_ref()
            .filter(|job| job.file_name.is_some() && job.file_name == context.print.file_name)
            .and_then(|job| job.file_position_bytes)
            .zip(self.gcode_indexes().built(context.print.id))
            .and_then(|(position, index)| index.nozzle_at(position))
            .map(|set| set.value);
        agent_bounds(&context.bounds, &self.config().envelope, file)
    }

    /// The speed in force on a print through this program: the last one sent,
    /// or one hundred percent, which every print starts at.
    pub(crate) fn speed_in_force(&self, print_id: PrintId) -> f64 {
        self.nozzle_watch()
            .speeds
            .get(&print_id)
            .copied()
            .unwrap_or(1.0)
    }

    /// Whose nozzle target stands on tool 0, the file's target having been set
    /// at `file_at`: the latest set through this program since then that still
    /// stands, leaving out `ignoring`, which is expiring.
    async fn nozzle_owner(
        &self,
        print_id: PrintId,
        file_at: u64,
        ignoring: Option<InterventionId>,
    ) -> Result<Owner, CoreError> {
        use crate::kinds::{ActionExecutedPayload, ActionRequestedPayload};

        let kinds = [ActionRequestedPayload::KIND, ActionExecutedPayload::KIND]
            .iter()
            .filter_map(|kind| printobserver_types::EventKind::new(*kind).ok())
            .collect();
        let events = self
            .stores()
            .events
            .history(crate::store::HistoryQuery {
                print_id,
                kinds,
                since: None,
                until: None,
                limit: Some(crate::store::MAX_HISTORY_LIMIT),
            })
            .await?;
        let requested: BTreeMap<crate::records::ActionId, PrintAction> = events
            .iter()
            .filter_map(printobserver_types::EventRecord::payload_as::<ActionRequestedPayload>)
            .filter_map(Result::ok)
            .map(|payload| (payload.action_id, payload.action))
            .collect();
        let active = self.stores().actions.active_interventions(print_id).await?;
        // Newest first, so the first nozzle target found is the latest.
        for executed in events
            .iter()
            .filter_map(printobserver_types::EventRecord::payload_as::<ActionExecutedPayload>)
            .filter_map(Result::ok)
        {
            let Some(PrintAction::SetToolTargetC {
                tool: TOOL,
                target_c,
                actor,
                ..
            }) = requested.get(&executed.action_id)
            else {
                continue;
            };
            let made = executed
                .file_position_bytes
                .and_then(|made| u64::try_from(made).ok())
                .unwrap_or(0);
            let standing = executed.intervention_id.is_none_or(|opened| {
                Some(opened) != ignoring && active.iter().any(|held| held.id == opened)
            });
            if made < file_at || !standing {
                return Ok(Owner::File);
            }
            return Ok(match actor.class() {
                ActorClass::Agent => Owner::Agent(*target_c),
                ActorClass::Operator => Owner::Person(*target_c),
                ActorClass::System => Owner::File,
            });
        }
        Ok(Owner::File)
    }

    /// What the rule does with the nozzle for one speed on one print, leaving
    /// out an intervention that is expiring.
    pub(crate) async fn nozzle_plan(
        &self,
        print_id: PrintId,
        factor: f64,
        ignoring: Option<InterventionId>,
    ) -> Result<Plan, CoreError> {
        let material = self.print_material(print_id).await?;
        let from_c = self
            .read_snapshot()
            .await
            .ok()
            .as_ref()
            .and_then(tool_target);
        let mut plan = Plan {
            factor,
            material,
            from_c,
            step: Step::NoEntry,
        };
        if self
            .holds_of(print_id)
            .await?
            .contains(&Adjustable::ToolTarget { tool: TOOL })
        {
            plan.step = Step::Held;
            return Ok(plan);
        }
        let Some(material) = plan.material.clone() else {
            return Ok(plan);
        };
        if nozzle_drop_c(&material, factor).is_none() {
            return Ok(plan);
        }
        let Some(file) = self.file_nozzle_now(print_id, true).await else {
            plan.step = Step::Unknown;
            return Ok(plan);
        };
        let figure = nozzle_for_speed(&material, factor, file.value).unwrap_or(file.value);
        let (to_c, agents) = match self.nozzle_owner(print_id, file.at, ignoring).await? {
            Owner::Person(at_c) => {
                plan.step = Step::LeftToPerson { at_c };
                return Ok(plan);
            }
            Owner::Agent(target) if target <= figure => (target, true),
            Owner::Agent(_) | Owner::File => (figure, false),
        };
        plan.step = if from_c.is_some_and(|from| (from - to_c).abs() < 0.5) {
            Step::Stay { at_c: to_c, agents }
        } else {
            Step::Move { to_c }
        };
        Ok(plan)
    }

    /// Wait for tool 0 to read within [`NOZZLE_WITHIN_C`] of `to_c`, for at
    /// most [`NOZZLE_HEAT_WAIT`] on the clock supervision is driven by:
    /// whether it got there, and what it last read.
    pub(crate) async fn nozzle_heated(&self, to_c: f64) -> (bool, Option<f64>) {
        let started = self.clock().elapsed();
        let mut read = None;
        loop {
            if let Ok(snapshot) = self.read_snapshot().await {
                read = tool_actual(&snapshot).or(read);
            }
            if read.is_some_and(|actual| actual >= to_c - NOZZLE_WITHIN_C) {
                return (true, read);
            }
            if self.clock().elapsed().saturating_sub(started) >= NOZZLE_HEAT_WAIT {
                return (false, read);
            }
            if crate::delay::Delay::new(HEAT_POLL).await.is_err() {
                return (false, read);
            }
        }
    }

    /// Note the speed in force on a print through this program, which a
    /// resume put back.
    pub(crate) fn note_speed_in_force(&self, print_id: PrintId, factor: f64) {
        self.nozzle_watch().speeds.insert(print_id, factor);
    }

    /// Note a speed this supervisor is about to send, which its own `M220` on
    /// the host's terminal is then read as.
    pub(crate) fn expect_own_speed(&self, factor: f64) {
        let until = std::time::Instant::now() + OWN_SPEED_SEEN_FOR;
        self.nozzle_watch()
            .own_speeds
            .push((whole_percent(factor), until));
    }

    /// What a speed the printer took leaves behind: the speed in force on its
    /// print, the file's target the rule now follows, the
    /// `nozzle_followed_speed` the plan records, and the answer's sentence.
    ///
    /// `cooled` is what the printer made of the nozzle target a slow-down sent
    /// after the speed, when it sent one.
    ///
    /// # Errors
    ///
    /// The store's own error when the record could not be written.
    pub(crate) async fn speed_followed(
        &self,
        print_id: PrintId,
        factor: f64,
        plan: &Plan,
        cooled: Option<Result<(), PrinterError>>,
    ) -> Result<NozzleAnswer, CoreError> {
        self.nozzle_watch().speeds.insert(print_id, factor);
        self.note_file_nozzle_followed(print_id).await;
        if let (Some(Err(error)), Some((to_c, _))) = (cooled, plan.sends()) {
            return Ok(NozzleAnswer {
                outcome: None,
                target_c: plan.from_c,
                message: format!(
                    "Speed went to {} {}, and the nozzle could not be sent to {}: {error}.",
                    plan.percent(),
                    plan.on_print(),
                    degrees(to_c)
                ),
            });
        }
        let (record, answer) = plan.settled();
        if let Some(record) = record {
            self.record_nozzle_followed(print_id, &record).await?;
        }
        Ok(answer)
    }

    /// Write one `nozzle_followed_speed` into a print's history.
    pub(crate) async fn record_nozzle_followed(
        &self,
        print_id: PrintId,
        payload: &NozzleFollowedSpeedPayload,
    ) -> Result<(), CoreError> {
        self.append_system_event(print_id, EventBody::of(payload)?)
            .await
            .map(drop)
    }

    /// A speed the host's terminal shows going out to the printer.
    ///
    /// One this supervisor sent is its own and says nothing more; any other
    /// went through `OctoPrint` without passing the rule, so a running print
    /// records it [`NozzleFollowOutcome::NotFollowed`], the nozzle left at its
    /// old target. A speed the print's own file sets is the file's.
    ///
    /// # Errors
    ///
    /// The store's own error when the running print could not be read or the
    /// record could not be written.
    pub(crate) async fn note_speed_on_terminal(&self, percent: f64) -> Result<(), CoreError> {
        let whole = whole_percent(percent / 100.0);
        let now = std::time::Instant::now();
        {
            let mut watch = self.nozzle_watch();
            watch.own_speeds.retain(|(_, until)| *until >= now);
            if let Some(index) = watch.own_speeds.iter().position(|(sent, _)| *sent == whole) {
                watch.own_speeds.remove(index);
                return Ok(());
            }
        }
        let Some(print) = self.running_print().await? else {
            return Ok(());
        };
        if let Some(index) = self.gcode_indexes().built(print.id)
            && index.sets_speed(percent)
        {
            return Ok(());
        }
        let factor = percent / 100.0;
        let material = self.print_material(print.id).await?;
        let from_c = self
            .read_snapshot()
            .await
            .ok()
            .as_ref()
            .and_then(tool_target);
        let on = material.as_deref().map_or_else(
            || "this print".to_owned(),
            |name| format!("this {name} print"),
        );
        let still = from_c.map_or_else(
            || "its old target".to_owned(),
            |from| format!("its old target of {}", degrees(from)),
        );
        let payload = NozzleFollowedSpeedPayload {
            feedrate_factor: factor,
            material,
            from_c,
            to_c: from_c,
            outcome: NozzleFollowOutcome::NotFollowed,
            message: format!(
                "Speed on {on} was set to {percent:.0}% by a command sent straight through \
                 OctoPrint, not through printobserver, so the nozzle did not follow it and is \
                 still at {still}."
            ),
        };
        self.nozzle_watch().speeds.insert(print.id, factor);
        self.record_nozzle_followed(print.id, &payload).await
    }

    /// Follow a nozzle target the print's file sets while a slow-down stands:
    /// once the job's position passes the line that sets it, and not before,
    /// the rule's figure for the speed in force under the new target is sent,
    /// through the one chokepoint, as the system.
    ///
    /// Nothing is sent while the speed in force asks no drop — the printer
    /// takes the file's own command then — nor while a person's target stands.
    ///
    /// # Errors
    ///
    /// The store's own error when what the rule reads could not be read, or
    /// the request could not be recorded.
    pub(crate) async fn follow_file_nozzle(
        &self,
        print_id: PrintId,
        state: &PrinterState,
    ) -> Result<(), CoreError> {
        // Nothing is sent between a resume and the print moving on
        // ([`crate::resume_restore`]).
        if !matches!(state, PrinterState::Printing) || self.standing_still(print_id) {
            return Ok(());
        }
        // The watch reads every running print, so it builds no index: one
        // that is not built has had no speed change the rule followed.
        let Some(file) = self.file_nozzle_now(print_id, false).await else {
            return Ok(());
        };
        let followed = self.nozzle_watch().followed_mark.insert(print_id, file.at);
        if followed.is_none_or(|at| at == file.at) {
            return Ok(());
        }
        let factor = self.speed_in_force(print_id);
        let plan = self.nozzle_plan(print_id, factor, None).await?;
        let Some((to_c, _)) = plan.sends() else {
            return Ok(());
        };
        let material = plan.material.as_deref().unwrap_or_default();
        if nozzle_drop_c(material, factor).is_none_or(|drop| drop <= 0.0) {
            return Ok(());
        }
        let reason = format!(
            "the file set the nozzle to {} while the print runs at {}, so the speed rule \
             follows it at {}",
            degrees(file.value),
            plan.percent(),
            degrees(to_c)
        );
        self.request_action(
            print_id,
            PrintAction::SetToolTargetC {
                tool: TOOL,
                target_c: to_c,
                duration_s: None,
                reason,
                actor: Actor::System,
            },
        )
        .await
        .map(drop)
    }

    /// Note the file's target the rule follows as of a speed change, so a
    /// target the file sets later is the one [`Self::follow_file_nozzle`]
    /// acts on.
    pub(crate) async fn note_file_nozzle_followed(&self, print_id: PrintId) {
        if let Some(file) = self.file_nozzle_now(print_id, false).await {
            self.nozzle_watch().followed_mark.insert(print_id, file.at);
        }
    }

    /// The target an expiring tool 0 intervention goes to instead of the value
    /// it replaced: the rule's figure for the speed in force, when the print's
    /// material has an entry and the file's target is known.
    pub(crate) async fn nozzle_after_expiry(
        &self,
        print_id: PrintId,
        expiring: InterventionId,
    ) -> Result<Option<f64>, CoreError> {
        let factor = self.speed_in_force(print_id);
        let plan = self.nozzle_plan(print_id, factor, Some(expiring)).await?;
        Ok(match plan.step {
            Step::Move { to_c } | Step::Stay { at_c: to_c, .. } => Some(to_c),
            Step::LeftToPerson { at_c } => Some(at_c),
            Step::NoEntry | Step::Held | Step::Unknown => None,
        })
    }

    /// Forget what the rule remembers of a print that has ended.
    pub(crate) fn forget_nozzle_follow(&self, print_id: PrintId) {
        let mut watch = self.nozzle_watch();
        watch.speeds.remove(&print_id);
        watch.followed_mark.remove(&print_id);
    }
}

/// A speed in whole percent, as a host's `M220` carries it.
fn whole_percent(factor: f64) -> i64 {
    format!("{:.0}", (factor * 100.0).round())
        .parse()
        .unwrap_or_default()
}

/// Tool 0's reported target.
fn tool_target(snapshot: &PrinterSnapshot) -> Option<f64> {
    snapshot
        .tools
        .first()
        .and_then(|heater| heater.target_c)
        .map(|target| target.value())
}

/// Tool 0's reported temperature.
fn tool_actual(snapshot: &PrinterSnapshot) -> Option<f64> {
    snapshot
        .tools
        .first()
        .and_then(|heater| heater.actual_c)
        .map(|actual| actual.value())
}

#[cfg(test)]
mod tests {
    use super::{nozzle_drop_c, nozzle_for_speed};

    /// The PETG table's figures at the speeds the journeys drive, against
    /// a file target of 250 C.
    #[test]
    fn petg_follows_the_table() {
        for (factor, target) in [
            (1.0, 250.0),
            (0.95, 250.0),
            (0.9, 250.0),
            (0.84, 247.0),
            (0.8, 245.0),
            (0.72, 243.0),
            (0.6, 240.0),
            (0.5, 240.0),
        ] {
            assert_eq!(
                nozzle_for_speed("PETG", factor, 250.0),
                Some(target),
                "{factor}"
            );
        }
        assert_eq!(nozzle_drop_c("petg", 0.8), Some(5.0));
        assert_eq!(nozzle_drop_c("PLA", 0.8), None);
    }
}
