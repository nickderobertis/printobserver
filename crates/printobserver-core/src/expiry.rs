//! A bounded intervention expires on its own, and nothing has to ask it to.
//!
//! The expiry driver is a thread [`Supervisor::new`] starts. It reads the
//! injected clock and nothing else, so expiry is driven by time passing and by
//! nothing else, and a test drives it by advancing that clock alone.
//!
//! # Time passing, not the wall clock moving
//!
//! An intervention's deadline is persisted as an absolute instant, so that a
//! restart knows when it was due. But a live expiry is decided on
//! [`Clock::elapsed`](crate::Clock::elapsed), which nothing steps: each
//! active intervention's remaining time is taken **once** from its persisted
//! deadline — when this supervisor applies it, or, for one a previous
//! supervisor left active, against the [`ClockReading`] this one took as it
//! started — and is counted down on the clock nothing steps from then on. A
//! host whose time synchronisation steps the wall clock therefore neither cuts
//! a bounded change short nor draws it out.
//!
//! Expiry has three outcomes and this module is the one place they are
//! decided, so that the sweep and a print's terminal cleanup cannot drift into
//! handling different sets of them:
//!
//! * **Restored** — the prior value went back, bounded by the same policy the
//!   original request passed.
//! * **Restore unavailable** — the printer reported no prior value, so there is
//!   nothing to put back and nothing is sent to the machine. Writing a guessed
//!   default would be inventing a value nobody observed.
//! * **Restore failed** — the restoration was refused, by policy or by the
//!   printer. The intervention is **settled** rather than left active, because
//!   the expiry did happen, and it reads back carrying the applied value the
//!   printer was left holding beside the prior value it should have been
//!   returned to: a reason string alone would not say what the machine is
//!   holding now, which is the whole point of recording it.
//!
//! The agent's bounded change of a setting the operator keeps does not expire at
//! all: it is settled as **held by the operator**, sending nothing
//! ([`crate::holds`]).
//!
//! A bounded change that runs out while its print stands still — stopped,
//! paused, or resumed and not yet moving — is none of the three yet: it sends
//! nothing, and is ended by the resume's putting back once the print moves on
//! ([`crate::resume_restore`]).
//!
//! Nothing here retries. A retry would be machinery this crate's manifest rule
//! forbids it, and absorbing a transient store failure belongs behind the store
//! port rather than here.

use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::records::{
    ActionKind, Actor, ActorClass, Intervention, InterventionId, InterventionOutcome,
    MaterialObjection, PolicyDecision, PrintAction, RejectionReason, SheetId, SheetObjection,
};
use crate::records::{CameraCheckId, CameraCheckObjection};
use printobserver_printer_api::Adjustable;
use printobserver_types::{PrintId, Timestamp};

use crate::clock::ClockReading;
use crate::decision::{DecisionInput, decide};
use crate::error::CoreError;
use crate::store::{EventDraft, SettleOutcome};
use crate::supervisor::Supervisor;

/// The active interventions this supervisor is counting down, each with the
/// reading of [`Clock::elapsed`](crate::Clock::elapsed) it expires at.
#[derive(Debug, Default)]
pub(crate) struct Deadlines {
    /// Each intervention, by its identifier, and when it expires.
    counting: Mutex<BTreeMap<InterventionId, (Intervention, Duration)>>,
    /// Whether the interventions a previous supervisor left active have been
    /// read and are being counted down.
    adopted: AtomicBool,
}

impl Deadlines {
    /// Count one intervention down from `reading`, replacing any count of it.
    fn count(&self, intervention: &Intervention, reading: ClockReading) {
        let due = reading.elapsed_at(intervention.expires_at);
        self.counting()
            .insert(intervention.id, (intervention.clone(), due));
    }

    /// Count one intervention down from `reading`, unless it is already.
    fn adopt(&self, intervention: &Intervention, reading: ClockReading) {
        let due = reading.elapsed_at(intervention.expires_at);
        self.counting()
            .entry(intervention.id)
            .or_insert_with(|| (intervention.clone(), due));
    }

    /// Stop counting one intervention down.
    fn forget(&self, intervention_id: InterventionId) {
        self.counting().remove(&intervention_id);
    }

    /// Every intervention whose count has reached `elapsed`, soonest first.
    fn due(&self, elapsed: Duration) -> Vec<Intervention> {
        let mut due: Vec<(Duration, Intervention)> = self
            .counting()
            .values()
            .filter(|(_, at)| *at <= elapsed)
            .map(|(intervention, at)| (*at, intervention.clone()))
            .collect();
        due.sort_by_key(|(at, _)| *at);
        due.into_iter()
            .map(|(_, intervention)| intervention)
            .collect()
    }

    /// The counts, held for one read or write.
    fn counting(
        &self,
    ) -> std::sync::MutexGuard<'_, BTreeMap<InterventionId, (Intervention, Duration)>> {
        self.counting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The reason a restoring request carries, so the record says why it was made.
const RESTORE_REASON: &str = "the bounded intervention expired";

/// The request that puts one adjustable back to the value the print started at.
///
/// It carries no duration: a restoration opens no intervention of its own. A
/// chamber fan speed's prior value is a speed; fans that ran on their own
/// before it have none, and are handed back to the firmware rather than
/// restored by a request ([`Supervisor::expire_intervention`]).
#[must_use]
pub fn restoring_action(adjustable: Adjustable, prior_value: f64) -> PrintAction {
    match adjustable {
        Adjustable::Feedrate => PrintAction::SetFeedrateFactor {
            factor: prior_value,
            duration_s: None,
            reason: RESTORE_REASON.to_owned(),
            actor: Actor::System,
        },
        Adjustable::Flowrate => PrintAction::SetFlowrateFactor {
            factor: prior_value,
            duration_s: None,
            reason: RESTORE_REASON.to_owned(),
            actor: Actor::System,
        },
        Adjustable::ToolTarget { tool } => PrintAction::SetToolTargetC {
            tool,
            target_c: prior_value,
            duration_s: None,
            reason: RESTORE_REASON.to_owned(),
            actor: Actor::System,
        },
        Adjustable::BedTarget => PrintAction::SetBedTargetC {
            target_c: prior_value,
            duration_s: None,
            reason: RESTORE_REASON.to_owned(),
            actor: Actor::System,
        },
        Adjustable::Fan => PrintAction::SetFanPercent {
            percent: prior_value,
            duration_s: None,
            reason: RESTORE_REASON.to_owned(),
            actor: Actor::System,
        },
        Adjustable::ChamberFan => PrintAction::SetChamberFan {
            percent: prior_value,
            duration_s: None,
            reason: RESTORE_REASON.to_owned(),
            actor: Actor::System,
        },
    }
}

/// What the material check objected to, naming what it compared.
// llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
fn material_detail(objection: &MaterialObjection) -> String {
    match objection {
        MaterialObjection::Mismatch(compared) => format!(
            "the file was sliced for {}, and spool {} on tool {} is {}",
            compared.sliced_for, compared.spool.name, compared.tool, compared.loaded
        ),
        MaterialObjection::Undeclared(uncompared) => format!(
            "{} names no `filament_type`, so it cannot be compared with spool {} on tool {}, \
             which is {}",
            uncompared.file_name, uncompared.spool.name, uncompared.tool, uncompared.loaded
        ),
        MaterialObjection::Unread {
            tool,
            spool,
            loaded,
            file_name,
            detail,
        } => format!(
            "the settings of {file_name} could not be read ({detail}), so it cannot be compared \
             with spool {} on tool {tool}, which is {loaded}",
            spool.name
        ),
    }
}

/// Sheets, as a list a sentence carries.
fn listed(sheets: &[SheetId]) -> String {
    sheets
        .iter()
        .map(SheetId::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

/// What the camera check a start names was refused for, naming the check.
fn camera_check_detail(camera_check: CameraCheckId, objection: &CameraCheckObjection) -> String {
    match objection {
        CameraCheckObjection::Unknown => format!(
            "no camera check {camera_check} is recorded: run `check-camera` on the empty sheet \
             and name the check it answers"
        ),
        CameraCheckObjection::NotAligned { verdict } => format!(
            "camera check {camera_check} found the camera {}, and only an `aligned` check may \
             be named: check the camera again once it is",
            verdict.as_str()
        ),
        CameraCheckObjection::OtherSheet {
            checked_on,
            declared,
        } => format!(
            "camera check {camera_check} was made on {}, and the manifest declares {}: check \
             the camera on the sheet the print goes down on",
            checked_on.as_str(),
            declared.as_str()
        ),
    }
}

/// What the sheet check objected to, naming what it compared.
// llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
fn sheet_detail(objection: &SheetObjection) -> String {
    match objection {
        SheetObjection::NotAllowed(compared) => format!(
            "the sheet table allows {} on {} and not on {}",
            compared.material,
            listed(&compared.allowed),
            compared.sheet
        ),
        SheetObjection::UnlistedMaterial { sheet, material } => format!(
            "the sheet table has no entry for {material}, so {sheet} is not known to suit it"
        ),
        SheetObjection::UnknownSheet {
            sheet,
            material,
            known,
        } => format!(
            "no entry of the sheet table lists {sheet}, so it is not known to suit {material}; \
             the sheets it names are {}",
            listed(known)
        ),
    }
}

/// The whole seconds of the agent's minimum interval still to wait, never
/// fewer than one: `since_last_s` is rounded down, so waiting this long is
/// always enough.
const fn interval_left_s(interval_s: i64, since_last_s: i64) -> i64 {
    let left = interval_s.saturating_sub(since_last_s);
    if left < 1 { 1 } else { left }
}

/// What a short or doubted spool was meant for: its tool, and the stretch of a
/// file with planned changes when it was named for one.
fn meant_for(tool: i64, segment: Option<u32>) -> String {
    match segment {
        Some(segment) => format!(" for segment {segment} on tool {tool}"),
        None => format!(" on tool {tool}"),
    }
}

/// Why policy refused a request, in words a reader of the record can act on.
#[must_use]
pub fn rejection_detail(reason: &RejectionReason) -> String {
    match reason {
        RejectionReason::OutOfBounds {
            adjustable,
            requested,
            allowed,
        } => format!(
            "{requested} is outside the {} to {} allowed for {adjustable}",
            allowed.min, allowed.max
        ),
        RejectionReason::ActorMayNotRequest {
            actor_class,
            action,
        } => format!("{actor_class:?} may not request {action:?}"),
        RejectionReason::HeldByOperator { adjustable } => held_detail(*adjustable),
        RejectionReason::NoActivePrint => "there is no active print to act on".to_owned(),
        RejectionReason::InvalidFromState { state } => {
            format!("this is not valid from {state:?}")
        }
        RejectionReason::MinIntervalNotElapsed {
            interval_s,
            since_last_s,
        } => interval_detail(*interval_s, *since_last_s),
        RejectionReason::UnsupportedAdjustable { adjustable } => {
            format!("this printer has no {adjustable}")
        }
        RejectionReason::InsufficientFilament {
            tool,
            spool_name,
            required_g,
            buffer_g,
            remaining_g,
            segment,
            ..
        } => format!(
            "spool {spool_name}{} holds {remaining_g}g, and the print needs {required_g}g and a \
             {buffer_g}g buffer",
            meant_for(*tool, *segment)
        ),
        RejectionReason::UnverifiedSpool {
            tool,
            spool_name,
            segment,
            ..
        } => format!(
            "spool {spool_name}{} is unverified",
            meant_for(*tool, *segment)
        ),
        RejectionReason::PlannedChangeWaiting {
            change_index,
            layer,
            z_mm,
            color,
        } => planned_change_detail(*change_index, *layer, *z_mm, color.as_deref()),
        RejectionReason::AnalysisUnavailable {
            file_name,
            waited_s,
        } => format!("{file_name} had no analysis after waiting {waited_s}s for one"),
        RejectionReason::MaterialRefused { objection } => material_detail(objection),
        RejectionReason::SheetRefused { objection } => sheet_detail(objection),
        RejectionReason::SheetNotDeclared => "the manifest declares no `sheet`, and every start \
             names the build sheet it goes down on; no override lets a start without one through"
            .to_owned(),
        RejectionReason::CameraCheckRefused {
            camera_check,
            objection,
        } => camera_check_detail(*camera_check, objection),
        RejectionReason::PrintAlreadyEnded => "this print's record has already ended".to_owned(),
        RejectionReason::PrintStillActive { state } => {
            format!("the printer shows this print's file still {state:?}")
        }
        RejectionReason::InterventionStillActive { intervention_id } => {
            format!("intervention {intervention_id} has neither expired nor been restored")
        }
        RejectionReason::PrintNotResumable { recovery_event_id } => format!(
            "recovery event {recovery_event_id} moved the printer while this print was paused, \
             and resuming would print the rest of the layer at the wrong height"
        ),
        RejectionReason::PrinterStopWaiting {
            stop_event_id,
            cause,
            since,
        } => stop_waiting_detail(*stop_event_id, *cause, *since),
        RejectionReason::PauseAlreadyPending => "OctoPrint already says this print is pausing \
             or paused, so no second pause was sent"
            .to_owned(),
        RejectionReason::SpoolRefused { message, .. }
        | RejectionReason::ContinueAtPrinter { message, .. }
        | RejectionReason::PauseStateChanging { message, .. }
        | RejectionReason::NozzleNotReady { message, .. } => message.clone(),
        RejectionReason::ResumeNotApproved { stop_event_id } => format!(
            "the printer stopped this print by itself (stop {stop_event_id}), and a resume \
             while it waits is sent only when it says a person approved it (`user_approved`)"
        ),
    }
}

/// Why a setting the operator keeps is not the agent's to change.
fn held_detail(adjustable: Adjustable) -> String {
    format!(
        "the operator keeps {adjustable} for this print, so the agent may not change it until \
         they release it"
    )
}

/// How much of the agent's minimum interval is left, and what to do about it.
fn interval_detail(interval_s: i64, since_last_s: i64) -> String {
    let left_s = interval_left_s(interval_s, since_last_s);
    format!(
        "the agent last acted {since_last_s}s ago and its minimum interval is {interval_s}s, so \
         {left_s}s of it are left: send the same request again after a look that waits at least \
         {left_s}s"
    )
}

/// Why a print waiting at a planned change refused a request.
fn planned_change_detail(change_index: u32, layer: u32, z_mm: f64, color: Option<&str>) -> String {
    format!(
        "the printer is waiting at planned change {}, for {} to be loaded for layer \
         {layer} (Z {z_mm} mm): a person finishes it on the printer, and nothing pauses, \
         resumes or adjusts the print until it carries on",
        change_index.saturating_add(1),
        color.unwrap_or("the next filament")
    )
}

/// Why a print the printer stopped by itself refused a request.
fn stop_waiting_detail(
    stop_event_id: printobserver_types::EventId,
    cause: crate::kinds::PrinterStopCause,
    since: Timestamp,
) -> String {
    format!(
        "the printer stopped this print by itself ({}) at {since} and waits at its own \
         screen for a person (stop {stop_event_id}): nothing pauses or adjusts the print \
         until it moves on",
        crate::printer_stop::cause_words(cause)
    )
}

impl Supervisor {
    /// Expire every bounded intervention whose time has passed.
    ///
    /// One intervention's failure does not cost the rest: every one that is due
    /// is attempted on the same sweep.
    ///
    /// The expiry driver calls this on its own poll. Its first sweep reads the
    /// interventions a previous supervisor left active and counts each down
    /// from the reading this supervisor took as it started; every later one
    /// reads nothing, because every intervention opened since is counted down
    /// from the moment it was applied.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when the interventions left active could
    /// not be read, which the next sweep reads again. A failure settling one of
    /// them is recorded on that intervention rather than answered here.
    pub async fn sweep_expired(&self) -> Result<(), CoreError> {
        self.adopt_left_active().await?;
        for intervention in self.deadlines().due(self.clock().elapsed()) {
            // One that runs out while its print stands still sends nothing:
            // it is ended once the print moves on ([`crate::resume_restore`]).
            if self.standing_still(intervention.print_id) {
                let print_id = intervention.print_id;
                self.deadlines().forget(intervention.id);
                self.defer_lapsed(intervention);
                // A putting back that ended as this one was deferred read
                // nothing to end, so what it left is ended here.
                // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
                if !self.standing_still(print_id) {
                    for left in self.take_lapsed(print_id) {
                        let _ = self.expire_intervention(&left).await;
                    }
                }
                continue;
            }
            let _ = self.expire_intervention(&intervention).await;
        }
        Ok(())
    }

    /// Count down every intervention a previous supervisor left active, once.
    async fn adopt_left_active(&self) -> Result<(), CoreError> {
        let deadlines = self.deadlines();
        if deadlines.adopted.load(Ordering::Acquire) {
            return Ok(());
        }
        // Every active intervention is due by the latest instant a deadline can
        // be recorded at, so this reads every one.
        for intervention in self
            .stores()
            .actions
            .due_interventions(Timestamp::latest())
            .await?
        {
            deadlines.adopt(&intervention, self.started());
        }
        deadlines.adopted.store(true, Ordering::Release);
        Ok(())
    }

    /// Count one intervention this supervisor just applied down from now.
    pub(crate) fn count_down(&self, intervention: &Intervention) {
        self.deadlines()
            .count(intervention, ClockReading::of(self.clock().as_ref()));
    }

    /// Stop counting down one intervention settled other than by expiring.
    pub(crate) fn stop_counting_down(&self, intervention_id: InterventionId) {
        self.deadlines().forget(intervention_id);
    }

    /// Expire every intervention still active on one print.
    ///
    /// Each takes the same three-way behaviour an ordinary expiry takes, and
    /// one that fails does not cost the rest.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when the print's active interventions
    /// could not be read.
    pub(crate) async fn expire_all_active(&self, print_id: PrintId) -> Result<(), CoreError> {
        for intervention in self.stores().actions.active_interventions(print_id).await? {
            let _ = self.expire_intervention(&intervention).await;
        }
        Ok(())
    }

    /// Expire one intervention: restore, report nothing to restore, or record
    /// that the restoration failed.
    ///
    /// Settling is once-only, so an intervention this and the expiry driver
    /// both reach answers the outcome that won rather than being restored
    /// twice. That is what lets a composition root expire what a restart left
    /// past its bound and record the outcome, whichever of the two got there
    /// first.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when the outcome could not be settled.
    pub async fn expire_intervention(
        &self,
        intervention: &Intervention,
    ) -> Result<InterventionOutcome, CoreError> {
        let outcome = self.expire_once(intervention).await?;
        self.deadlines().forget(intervention.id);
        Ok(outcome)
    }

    /// Expire one intervention, whatever was counting it down.
    async fn expire_once(
        &self,
        intervention: &Intervention,
    ) -> Result<InterventionOutcome, CoreError> {
        if intervention.outcome != InterventionOutcome::StillActive {
            return Ok(intervention.outcome.clone());
        }
        // Another expiry may have reached it first — the driver's sweep, a
        // close-out, a start's reconciliation — so it is read again once this
        // one holds the print's expiries, and one already settled is answered
        // with the outcome that won rather than put back a second time.
        let _expiring = self.expiring().acquire(intervention.print_id).await;
        let still_active = self
            .stores()
            .actions
            .active_interventions(intervention.print_id)
            .await?
            .iter()
            .any(|active| active.id == intervention.id);
        if !still_active {
            // Settling is once-only, so this writes nothing and answers the
            // outcome already settled.
            return self
                .settle(intervention, InterventionOutcome::RestoreUnavailable)
                .await;
        }
        // The agent's change of a setting the operator keeps is no longer timed
        // ([`crate::holds`]); one still active here is one the hold could not
        // settle itself.
        if self
            .holds_of(intervention.print_id)
            .await?
            .contains(&intervention.adjustable)
            && self.asked_by_agent(intervention).await?
        {
            return self
                .settle(intervention, InterventionOutcome::HeldByOperator)
                .await;
        }
        let Some(prior_value) = intervention.prior_value else {
            // Chamber fans with no prior speed ran on their own before it, and
            // are handed back to the firmware.
            if intervention.adjustable == Adjustable::ChamberFan {
                let outcome = self.hand_chamber_fans_back(intervention.print_id).await?;
                return self.settle(intervention, outcome).await;
            }
            return self
                .settle(intervention, InterventionOutcome::RestoreUnavailable)
                .await;
        };
        // An expiring nozzle target goes to the speed rule's figure for the
        // speed in force, when the rule follows this print, rather than to the
        // target it replaced ([`crate::nozzle_follow`]).
        let restored_to = match intervention.adjustable {
            Adjustable::ToolTarget { tool: 0 } => self
                .nozzle_after_expiry(intervention.print_id, intervention.id)
                .await?
                .unwrap_or(prior_value),
            _ => prior_value,
        };
        let outcome = self.restore(intervention, restored_to).await?;
        self.settle(intervention, outcome).await
    }

    /// Put one adjustable back, bounded by the same policy the request passed.
    async fn restore(
        &self,
        intervention: &Intervention,
        prior_value: f64,
    ) -> Result<InterventionOutcome, CoreError> {
        let requested_at = self.clock().now();
        let action = restoring_action(intervention.adjustable, prior_value);
        let actor = action.actor().clone();
        let print = self.stores().prints.print(intervention.print_id).await?;
        let bounds = self
            .bounds_for(print.as_ref(), intervention.print_id)
            .await?;
        let decision = decide(&DecisionInput {
            action: &action,
            actor: &actor,
            requested_at,
            print: print.as_ref(),
            // A restoration is judged from no state: see `DecisionInput`.
            printer_state: None,
            bounds: &bounds.effective,
            envelope: &self.config().envelope,
            since_last_agent_action: None,
            // What the operator keeps binds the agent alone.
            held: &BTreeSet::new(),
        });
        let request = crate::records::ActionRequest {
            action,
            actor,
            requested_at,
        };
        let issued = self.issue_action(request, decision, None).await?;
        if let PolicyDecision::Rejected(reason) = &issued.record.decision {
            return Ok(InterventionOutcome::RestoreFailed {
                reason: rejection_detail(reason),
            });
        }
        if let Some(error) = issued.printer_error() {
            return Ok(InterventionOutcome::RestoreFailed {
                reason: error.to_string(),
            });
        }
        Ok(InterventionOutcome::Restored)
    }

    /// Hand the chamber's fans back to the firmware, which a bounded fan speed
    /// that expired over fans running on their own puts back: refused when
    /// the envelope grants the system no chamber fan speed, as a restoring
    /// request would be.
    async fn hand_chamber_fans_back(
        &self,
        print_id: PrintId,
    ) -> Result<InterventionOutcome, CoreError> {
        let granted = self
            .config()
            .envelope
            .actions
            .get(&ActorClass::System)
            .is_some_and(|kinds| kinds.contains(&ActionKind::SetChamberFan));
        if !granted {
            return Ok(InterventionOutcome::RestoreFailed {
                reason: rejection_detail(&RejectionReason::ActorMayNotRequest {
                    actor_class: ActorClass::System,
                    action: ActionKind::SetChamberFan,
                }),
            });
        }
        Ok(
            match self
                .issue_decided_action(crate::supervisor::Decided::ChamberFansBack { print_id })
                .await?
            {
                crate::supervisor::IssuedAs::ChamberFansBack(Ok(())) => {
                    InterventionOutcome::Restored
                }
                crate::supervisor::IssuedAs::ChamberFansBack(Err(error)) => {
                    InterventionOutcome::RestoreFailed {
                        reason: error.to_string(),
                    }
                }
                // The chokepoint answers each request in its own kind.
                crate::supervisor::IssuedAs::Action(_)
                | crate::supervisor::IssuedAs::Recovery(_)
                | crate::supervisor::IssuedAs::PutBack(_) => {
                    return Err(CoreError::Unrepresentable {
                        detail: "the chamber fans' return was answered as another request"
                            .to_owned(),
                    });
                }
            },
        )
    }

    /// Settle one intervention a resume's putting back ended, with what became
    /// of its setting, under the print's expiries, and stop counting it down.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when the outcome could not be settled.
    pub(crate) async fn settle_expired(
        &self,
        intervention: &crate::records::Intervention,
        outcome: InterventionOutcome,
    ) -> Result<InterventionOutcome, CoreError> {
        let _expiring = self.expiring().acquire(intervention.print_id).await;
        let settled = self.settle(intervention, outcome).await;
        self.deadlines().forget(intervention.id);
        settled
    }

    /// Settle one intervention, answering the outcome that won. The caller
    /// holds the print's expiries.
    pub(crate) async fn settle(
        &self,
        intervention: &Intervention,
        outcome: InterventionOutcome,
    ) -> Result<InterventionOutcome, CoreError> {
        let settled = self
            .stores()
            .actions
            .settle_intervention(intervention.id, outcome)
            .await?;
        Ok(match settled {
            // Written into the print's own history, because what became of a
            // bounded change is the whole point of it having been bounded: an
            // outcome that reached the intervention row and went no further
            // would be one no read of this system could answer.
            SettleOutcome::Settled {
                intervention: settled,
            } => {
                self.append_expiry_event(intervention, settled.outcome.clone())
                    .await?;
                settled.outcome
            }
            SettleOutcome::AlreadySettled { outcome } => outcome,
        })
    }

    /// Write what became of one bounded intervention into the print's history.
    async fn append_expiry_event(
        &self,
        intervention: &Intervention,
        outcome: InterventionOutcome,
    ) -> Result<(), CoreError> {
        self.stores()
            .events
            .append_event(EventDraft {
                print_id: Some(intervention.print_id),
                source: crate::kinds::system_source(),
                received_at: self.clock().now(),
                body: printobserver_types::EventBody::of(
                    &crate::kinds::InterventionExpiredPayload {
                        intervention_id: intervention.id,
                        adjustable: intervention.adjustable,
                        outcome,
                    },
                )?,
                raw: None,
            })
            .await?;
        Ok(())
    }
}
