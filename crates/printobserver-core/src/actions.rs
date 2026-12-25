//! The one path an action takes, whoever asked for it.
//!
//! # An action is written into the history as it happens
//!
//! Every request appends an [`ActionRequestedPayload`], carrying the whole
//! action — its own values and the reason the actor gave for it. A rejection
//! appends the decision beside it and an execution appends what it opened. The
//! reason a mutating request is required to carry is what makes the history
//! worth reading afterwards, and a reason that reached the `actions` table and
//! no further would be a reason nothing could ever read back.
//!
//! The agent, an operator, the command line and a client all arrive here. There
//! is no second path: [`Supervisor::request_action`] gathers what the decision
//! is taken from, takes it, and hands the pair to
//! [`Supervisor::issue_decided_action`], which is the only function of this
//! crate that reaches an action method of the printer port.

use crate::preflight::Overrides;
use crate::records::{
    AcknowledgementDisposition, ActionRecord, ActionRequest, Actor, ActorClass, EffectiveBounds,
    Intervention, InterventionOutcome, JobManifest, PolicyDecision, Preflight, PrintAction,
    PrintRecord, RejectionReason,
};
use printobserver_printer_api::{Adjustable, ChamberFanMode};
use printobserver_printer_api::{PrinterSnapshot, PrinterState};
use printobserver_types::{EventBody, EventId, EventSource, FileName, PrintId, Timestamp};

use crate::bounds::{Bounds, effective_bounds};
use crate::clock::plus_seconds;
use crate::decision::{DecisionInput, adjustment, changes_the_machine, decide};
use crate::error::CoreError;
use crate::kinds::{
    ActionExecutedPayload, ActionRejectedPayload, ActionRequestedPayload, PreflightCheckedPayload,
    agent_source, operator_source, system_source,
};
use crate::resumes::Over;
use crate::store::EventDraft;
use crate::supervisor::{Issued, Supervisor};

/// What became of one request, from the decision through to its intervention.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionOutcome {
    /// The record of the request and the decision taken on it.
    pub record: ActionRecord,
    /// What the printer made of it, absent when it was rejected.
    pub executed: Option<Result<(), printobserver_printer_api::PrinterError>>,
    /// The bounded intervention it opened, when it opened one.
    pub intervention: Option<Intervention>,
    /// What a speed change did with the nozzle, by the speed rule
    /// ([`crate::nozzle_follow`]); absent for every other request.
    pub nozzle: Option<crate::nozzle_follow::NozzleAnswer>,
    /// The check an operator's resume was decided on
    /// ([`crate::resume_restore`]): the nozzle's temperature, and whether the
    /// printer warms it first. Absent for every other request.
    pub resume: Option<crate::resume_restore::ResumeCheck>,
}

impl ActionOutcome {
    /// What became of one request the chokepoint answered, with the bounded
    /// intervention it opened.
    fn of(issued: Issued, intervention: Option<Intervention>) -> Self {
        Self {
            record: issued.record,
            executed: issued.executed,
            intervention,
            nozzle: issued.nozzle,
            resume: issued.resume_check.map(|check| *check),
        }
    }

    /// The decision policy took on the request.
    #[must_use]
    pub const fn decision(&self) -> &PolicyDecision {
        &self.record.decision
    }
}

/// What stood before an adjustment, which a bounded one puts back.
#[derive(Debug, Clone, Copy)]
struct Prior<'a> {
    /// The printer's snapshot, read before the request.
    snapshot: Option<&'a PrinterSnapshot>,
    /// How the chamber's fans ran before the request.
    chamber_fan: ChamberFanMode,
    /// The speed in force through this program before the request, which a
    /// printer reporting no speed leaves as the one to put back.
    speed: f64,
}

/// Where an event about one actor's action came from.
pub(crate) fn source_of(actor: &Actor) -> EventSource {
    match actor.class() {
        ActorClass::Agent => agent_source(),
        ActorClass::Operator => operator_source(),
        ActorClass::System => system_source(),
    }
}

/// How long a bounded change stands for, when the request bounds it.
fn duration_of(action: &PrintAction) -> Option<i64> {
    match action {
        PrintAction::SetFeedrateFactor { duration_s, .. }
        | PrintAction::SetFlowrateFactor { duration_s, .. }
        | PrintAction::SetToolTargetC { duration_s, .. }
        | PrintAction::SetBedTargetC { duration_s, .. }
        | PrintAction::SetFanPercent { duration_s, .. }
        | PrintAction::SetChamberFan { duration_s, .. } => *duration_s,
        PrintAction::RestoreChamber { .. }
        | PrintAction::Pause { .. }
        | PrintAction::Resume { .. }
        | PrintAction::Cancel { .. }
        | PrintAction::StartPrint { .. }
        | PrintAction::AcknowledgeFailure { .. }
        | PrintAction::ClosePrint { .. } => None,
    }
}

/// What the printer reported for one adjustable, when it reported anything.
///
/// Absent means the printer reported no value for it, which is what makes an
/// intervention's expiry restore nothing and say so rather than writing a
/// guessed default onto the machine. A snapshot reports no chamber fan speed:
/// the fan mode standing for a print is the supervisor's own
/// ([`crate::chamber`]).
#[must_use]
pub fn reported_value(snapshot: &PrinterSnapshot, adjustable: Adjustable) -> Option<f64> {
    let reported = match adjustable {
        Adjustable::ChamberFan => None,
        Adjustable::Feedrate => snapshot.feedrate_factor,
        Adjustable::Flowrate => snapshot.flowrate_factor,
        Adjustable::Fan => snapshot.fan_percent,
        Adjustable::BedTarget => snapshot.bed.as_ref().and_then(|heater| heater.target_c),
        Adjustable::ToolTarget { tool } => usize::try_from(tool)
            .ok()
            .and_then(|index| snapshot.tools.get(index))
            .and_then(|heater| heater.target_c),
    };
    reported.map(|value| value.value())
}

impl Supervisor {
    /// Request one action against one print.
    ///
    /// The same call an operator's action makes, an agent's action makes and a
    /// client's action makes. A rejected request reaches no action method of
    /// the printer port at all, and the rejection is persisted carrying its own
    /// reason so that the caller can ask again inside the range.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when the decision, the execution or the
    /// intervention could not be recorded. A refusal by the printer is not an
    /// error: it is recorded and reported in [`ActionOutcome::executed`].
    ///
    /// A start may be made against a print other than `print_id`: it is
    /// recorded against [`Self::print_to_start`]'s, which the answer's record
    /// names.
    pub async fn request_action(
        &self,
        print_id: PrintId,
        action: PrintAction,
    ) -> Result<ActionOutcome, CoreError> {
        // A start that will need an analysis waits for it before it holds the
        // resolution of prints, so the wait holds up no alert and no read.
        if let PrintAction::StartPrint { file_name, .. } = &action {
            // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
            self.await_analysis(file_name, action.actor()).await?;
        }
        // A start holds every resolution of a print from the read that chooses
        // its print until the printer has been asked to start: a read between
        // the two would find the machine idle and close the print just opened.
        // A close holds it too, from the read that finds the record over until
        // the record is ended, so no other read closes it in between.
        let (_starting, print_id) = match &action {
            PrintAction::StartPrint { file_name, .. } => {
                let resolving = self.resolving().await;
                (
                    Some(resolving),
                    self.print_to_start(print_id, file_name).await?,
                )
            }
            PrintAction::ClosePrint { .. } => (Some(self.resolving().await), print_id),
            _ => (None, print_id),
        };
        let actor = action.actor().clone();
        // An agent's adjustment holds the print's holds from its decision until
        // its own timer is recorded, so a hold comes wholly before or after it.
        let _holding = if actor.class() == ActorClass::Agent && adjustment(&action).is_some() {
            Some(self.holding().acquire(print_id).await)
        } else {
            None
        };
        let kept = self.holds_of(print_id).await?;
        let requested_at = self.clock().now();
        let print = self.stores().prints.print(print_id).await?;
        let bounds = self.bounds_for(print.as_ref(), print_id).await?;
        let held = self
            .bounds_held_to(print_id, &action, bounds.effective)
            .await;
        let snapshot = self.read_snapshot().await.ok();
        // The fans' mode before this request, which a bounded speed puts back.
        let chamber_fan_before = self.chamber_fan_standing(print_id);
        // The speed in force before this request, which a bounded speed puts
        // back when the printer reports none.
        let speed_before = self.speed_in_force(print_id);
        let since_last_agent_action = if actor.class() == ActorClass::Agent {
            self.since_last_agent_action(print_id).await?
        } else {
            None
        };
        let mut decision = decide(&DecisionInput {
            action: &action,
            actor: &actor,
            requested_at,
            print: print.as_ref(),
            printer_state: snapshot.as_ref().map(|taken| &taken.connection),
            bounds: &held,
            envelope: &self.config().envelope,
            since_last_agent_action,
            held: &kept,
        });
        let preflight = self
            .check_accepted(&action, print.as_ref(), &mut decision)
            .await?;
        let closing_state = self
            .check_accepted_close(&action, print.as_ref(), &mut decision)
            .await?;
        let request = ActionRequest {
            action: action.clone(),
            actor: actor.clone(),
            requested_at,
        };
        let issued = self.issue_action(request, decision, Some(print_id)).await?;
        let source = source_of(&actor);
        let requested = self
            .write_decision_down(print_id, &source, &action, &issued, preflight.as_ref())
            .await?;
        if !issued.succeeded() {
            return Ok(ActionOutcome::of(issued, None));
        }
        self.note_stop_carried_out(print_id, &action);
        self.follow_an_accepted_action(print_id, &action, snapshot.as_ref(), requested)
            .await?;
        if let PrintAction::StartPrint {
            manifest,
            file_name,
            ..
        } = &action
        {
            self.follow_the_start(print_id, file_name, manifest, &issued, preflight)
                .await?;
        }
        let intervention = self
            .open_bounded_intervention(
                print_id,
                &action,
                &issued,
                Prior {
                    snapshot: snapshot.as_ref(),
                    chamber_fan: chamber_fan_before,
                    speed: speed_before,
                },
                requested_at,
            )
            .await?;
        self.write_execution_down(print_id, source, &issued, intervention.as_ref())
            .await?;
        self.follow_the_close(print_id, &action, closing_state.as_ref())
            .await?;
        Ok(ActionOutcome::of(issued, intervention))
    }

    /// The decision taken, or — for a pause, a resume or an adjustment of a
    /// print waiting at a planned change — its refusal, whoever asks and
    /// whatever else the decision found: a person at the printer is finishing
    /// the change.
    async fn refusing_while_waiting(
        &self,
        action: &PrintAction,
        print: Option<&PrintRecord>,
        decided: PolicyDecision,
    ) -> Result<PolicyDecision, CoreError> {
        let open = print.filter(|print| print.ended_at.is_none());
        let Some(print) =
            open.filter(|_| crate::planned::REFUSED_WHILE_WAITING.contains(&action.kind()))
        else {
            return Ok(decided);
        };
        Ok(match self.planned_change_waiting(print.id).await? {
            Some(waiting) => PolicyDecision::Rejected(waiting.refusal()),
            None => decided,
        })
    }

    /// Write one request into its print's history: what was asked for, the
    /// filament check a start was held to, and the rejection when there was
    /// one.
    async fn write_decision_down(
        &self,
        print_id: PrintId,
        source: &EventSource,
        action: &PrintAction,
        issued: &Issued,
        preflight: Option<&Preflight>,
    ) -> Result<EventId, CoreError> {
        // Every request is written down here, taken or refused.
        self.note_stop_asked(print_id, action);
        let requested = self
            .append_action_event(
                print_id,
                source.clone(),
                EventBody::of(&ActionRequestedPayload {
                    action_id: issued.record.id,
                    action: action.clone(),
                    actor: action.actor().clone(),
                })?,
            )
            .await?;
        // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
        if let Some(checked) = preflight {
            self.append_action_event(
                print_id,
                source.clone(),
                EventBody::of(&PreflightCheckedPayload {
                    preflight: checked.clone(),
                    action_id: Some(issued.record.id),
                })?,
            )
            .await?;
        }
        if let PolicyDecision::Rejected(_) = &issued.record.decision {
            self.append_action_event(
                print_id,
                source.clone(),
                EventBody::of(&ActionRejectedPayload {
                    action_id: issued.record.id,
                    decision: issued.record.decision.clone(),
                })?,
            )
            .await?;
        }
        Ok(requested)
    }

    /// What an accepted request is checked against beyond the decision, and
    /// what it reads first.
    ///
    /// A pause, a resume or an adjustment of a print waiting at a planned
    /// change is refused first, whatever the decision found.
    ///
    /// A start is held to the filament, material and sheet checks
    /// ([`crate::preflight`]), whose refusal replaces the decision and whose
    /// finding is answered. A cancel
    /// reads where the print had got first: `OctoPrint` clears a job's
    /// position as it cancels, so this is where the print is known to stop.
    async fn check_accepted(
        &self,
        action: &PrintAction,
        print: Option<&PrintRecord>,
        decision: &mut PolicyDecision,
    ) -> Result<Option<Preflight>, CoreError> {
        *decision = self
            .refusing_while_waiting(action, print, decision.clone())
            .await?;
        if !matches!(
            decision,
            PolicyDecision::Rejected(RejectionReason::PlannedChangeWaiting { .. })
        ) {
            *decision = self
                .refusing_while_stopped(action, print, decision.clone())
                .await;
        }
        if *decision != PolicyDecision::Accepted {
            return Ok(None);
        }
        match action {
            PrintAction::StartPrint {
                file_name,
                manifest,
                override_filament_check,
                override_material_check,
                override_sheet_check,
                actor,
                ..
            } => {
                let asked = Overrides {
                    filament: (*override_filament_check).into(),
                    material: (*override_material_check).into(),
                    sheet: (*override_sheet_check).into(),
                };
                let (checked, refusal) = self
                    .check_start(
                        file_name,
                        manifest.sheet.as_deref(),
                        &manifest.segment_spools,
                        manifest.camera_check,
                        actor,
                        asked,
                    )
                    .await?;
                if let Some(reason) = refusal {
                    *decision = PolicyDecision::Rejected(reason);
                }
                Ok(Some(checked))
            }
            PrintAction::Resume { actor, .. } => {
                if let Some(print) = print
                    && let Some(recovery_event_id) = self.recovery_while_open(print).await?
                {
                    *decision = PolicyDecision::Rejected(RejectionReason::PrintNotResumable {
                        recovery_event_id,
                    });
                }
                // Before an operator's resume, the printer is checked ready:
                // a cold nozzle the printer does not warm itself is refused,
                // and nothing heats it from here ([`crate::resume_restore`]).
                if let (Some(print), PolicyDecision::Accepted, ActorClass::Operator) =
                    (print, &*decision, actor.class())
                {
                    let (refusal, check) = self.check_before_resume(print.id).await?;
                    if let Some(refusal) = refusal {
                        *decision = PolicyDecision::Rejected(refusal);
                    }
                    self.keep_resume_check(print.id, check);
                }
                Ok(None)
            }
            PrintAction::Cancel { .. } => {
                // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
                if let Some(print) = print
                    && let Ok(job) = self.read_job().await
                {
                    self.record_position_from(print, &job, self.clock().now())
                        .await?;
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    /// What a start the printer took records: its manifest, attached to its
    /// print; that this supervisor saw its print begin; and the print's
    /// `print_started` naming the start, the spools loaded, the check it passed
    /// and the camera check its manifest named — unless the print has one.
    // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
    async fn follow_the_start(
        &self,
        print_id: PrintId,
        file_name: &FileName,
        manifest: &JobManifest,
        issued: &Issued,
        preflight: Option<Preflight>,
    ) -> Result<(), CoreError> {
        self.attach_manifest(print_id, manifest.clone()).await?;
        self.note_seen_running(print_id);
        // A print homes the machine as it starts, so Z is where its own
        // G-code put it from here on.
        self.trust_z();
        if self.print_started_of(print_id).await?.is_none() {
            self.record_print_started(
                print_id,
                Some(file_name.as_str().to_owned()),
                Some(issued.record.id),
                preflight,
                manifest.camera_check,
            )
            .await?;
        }
        Ok(())
    }

    /// The print a start is made against.
    ///
    /// Starting a job begins a print of its own. So the printer is read first,
    /// which closes every open print that read shows is over exactly as any
    /// other read does ([`crate::listing`]), and when no print is open after it
    /// one is opened for the file the start names — with no provider
    /// identifier, and no sighting of a job until a read finds it running. A
    /// print still open after the read leaves a start made against the print
    /// asked for, as it always was: a printer running or holding a job refuses
    /// a start whichever print it is recorded against. A start naming no print
    /// — under an identifier minted for it — or one no record holds is made
    /// against the open print instead, so its refusal is recorded against a
    /// print that exists and reads as a start naming that print's does.
    async fn print_to_start(
        &self,
        asked: PrintId,
        file_name: &FileName,
    ) -> Result<PrintId, CoreError> {
        if let Some(observed) = self.observe_job().await {
            self.settle_open_prints(&observed).await?;
        }
        if let Some(open) = self.stores().prints.open_prints().await?.first() {
            let recorded = self.stores().prints.print(asked).await?.is_some();
            return Ok(if recorded { asked } else { open.id });
        }
        let opened = self
            .stores()
            .prints
            .open_print(None, Some(file_name.as_str().to_owned()))
            .await?;
        Ok(opened.id)
    }

    /// What one action that went through does to what the supervisor holds of
    /// its print: the detector's pause, the agent's own pause
    /// ([`crate::resumes`]), what holds it, and whether the running turn
    /// acknowledged its event by command.
    async fn follow_an_accepted_action(
        &self,
        print_id: PrintId,
        action: &PrintAction,
        snapshot: Option<&PrinterSnapshot>,
        requested: EventId,
    ) -> Result<(), CoreError> {
        // Only a change to the machine starts the agent's interval again.
        if action.actor().class() == ActorClass::Agent && changes_the_machine(action.kind()) {
            self.note_agent_action(print_id, self.clock().paced());
        }
        self.follow_the_detectors_pause(print_id, action, snapshot);
        match (action.actor().class(), action) {
            (ActorClass::Agent, PrintAction::Pause { .. }) => self.note_agent_pause(print_id),
            (_, PrintAction::Resume { .. } | PrintAction::Cancel { .. }) => {
                self.note_pause_lifted(print_id);
            }
            _ => {}
        }
        match action {
            PrintAction::Pause { .. } => self.note_pause_asked(print_id),
            PrintAction::Resume { .. } | PrintAction::Cancel { .. } => {
                self.forget_pause_asked(print_id);
            }
            _ => {}
        }
        if action.actor().class() == ActorClass::Agent
            && matches!(action, PrintAction::AcknowledgeFailure { .. })
        {
            self.note_acknowledged_by_turn(print_id);
        }
        self.follow_a_pause_or_resume(print_id, action, requested)
            .await
    }

    /// What one action that went through does to a pause the detector made.
    ///
    /// An agent's adjustment to a print the detector's pause is holding earns
    /// the print its resume ([`crate::detector`]); an agent's acknowledgement
    /// with `stop` leaves the pause for a person; and a print somebody else
    /// resumed or cancelled is no longer the detector's to hold.
    fn follow_the_detectors_pause(
        &self,
        print_id: PrintId,
        action: &PrintAction,
        snapshot: Option<&PrinterSnapshot>,
    ) {
        if !self.detector_paused(print_id) {
            return;
        }
        let paused = snapshot.is_some_and(|taken| taken.connection == PrinterState::Paused);
        match (action.actor().class(), action) {
            (ActorClass::Agent, _) if adjustment(action).is_some() && paused => {
                self.note_adjustment_while_paused(print_id, action.reason());
            }
            (
                ActorClass::Agent,
                PrintAction::AcknowledgeFailure {
                    disposition: AcknowledgementDisposition::Stop,
                    ..
                },
            )
            | (_, PrintAction::Resume { .. } | PrintAction::Cancel { .. }) => {
                self.forget_detector_pause(print_id);
            }
            _ => {}
        }
    }

    /// Write one execution into its print's history, with the intervention it
    /// opened and where the print had last been read to have got: what places
    /// the change against the commands its file sets the same thing with.
    async fn write_execution_down(
        &self,
        print_id: PrintId,
        source: EventSource,
        issued: &Issued,
        intervention: Option<&Intervention>,
    ) -> Result<(), CoreError> {
        let file_position_bytes = self
            .stores()
            .filament
            .file_position(print_id)
            .await
            .ok()
            .flatten()
            .map(|position| position.bytes);
        self.append_action_event(
            print_id,
            source,
            EventBody::of(&ActionExecutedPayload {
                action_id: issued.record.id,
                intervention_id: intervention.map(|opened| opened.id),
                file_position_bytes,
            })?,
        )
        .await
        .map(drop)
    }

    /// Append one event about an action, sourced from whoever asked for it,
    /// answering the event it was written as.
    async fn append_action_event(
        &self,
        print_id: PrintId,
        source: EventSource,
        body: EventBody,
    ) -> Result<EventId, CoreError> {
        let written = self
            .stores()
            .events
            .append_event(EventDraft {
                print_id: Some(print_id),
                source,
                received_at: self.clock().now(),
                body,
                raw: None,
            })
            .await?;
        Ok(written.id)
    }

    /// What a pause or a resume that went through does to what holds its
    /// print ([`crate::resumes`]): a pause holds it over the reason it was
    /// asked for, under the request's own event, and a resume ends whatever
    /// held it and is recorded as it is sent.
    async fn follow_a_pause_or_resume(
        &self,
        print_id: PrintId,
        action: &PrintAction,
        requested: EventId,
    ) -> Result<(), CoreError> {
        if !matches!(
            action,
            PrintAction::Pause { .. } | PrintAction::Resume { .. }
        ) {
            return Ok(());
        }
        let print = self.stores().prints.print(print_id).await?;
        let Some(print) = print.filter(|print| print.ended_at.is_none()) else {
            return Ok(());
        };
        match action {
            PrintAction::Pause { reason, actor } => {
                self.note_held(
                    print.id,
                    Some(Over::asked(actor.class(), reason, requested)),
                    false,
                );
                Ok(())
            }
            PrintAction::Resume { actor, .. } => {
                self.note_resumed_here(&print, actor.class()).await
            }
            _ => Ok(()),
        }
    }

    /// The bounds one request is decided by: the print's, and for an agent's
    /// adjustment its own correction limits beside them, at the file's nozzle
    /// target where the print is now ([`crate::nozzle_follow`]).
    async fn bounds_held_to(
        &self,
        print_id: PrintId,
        action: &PrintAction,
        effective: EffectiveBounds,
    ) -> EffectiveBounds {
        if action.actor().class() == ActorClass::Agent && adjustment(action).is_some() {
            self.agent_bounds_for(print_id, &effective).await
        } else {
            effective
        }
    }

    /// The bounds in force for one print: the envelope, narrowed by its manifest.
    pub(crate) async fn bounds_for(
        &self,
        print: Option<&PrintRecord>,
        print_id: PrintId,
    ) -> Result<Bounds, CoreError> {
        let manifest = if print.is_some() {
            self.stores().prints.manifest(print_id).await?
        } else {
            None
        };
        Ok(effective_bounds(&self.config().envelope, manifest.as_ref()))
    }

    /// Store a print's manifest, recording every range it asked wider than the
    /// envelope's, so that nobody has to wonder later which bound applied.
    async fn attach_manifest(
        &self,
        print_id: PrintId,
        manifest: crate::records::JobManifest,
    ) -> Result<(), CoreError> {
        let narrowed = effective_bounds(&self.config().envelope, Some(&manifest));
        self.stores()
            .prints
            .put_manifest(print_id, manifest)
            .await?;
        for narrowing in narrowed.narrowings {
            self.stores()
                .prints
                .record_narrowing(print_id, narrowing)
                .await?;
        }
        Ok(())
    }

    /// Open the bounded intervention an accepted adjustment asked for.
    ///
    /// An adjustable changed again before its expiry supersedes the earlier
    /// intervention rather than stacking with it, and the later one carries the
    /// earlier's prior value forward so that restoring still reaches the value
    /// the print started from. A chamber fan speed's prior value is the speed
    /// the fans were held at before it, and none when they ran on their own,
    /// which is what its expiry hands them back to. A part-cooling fan speed's
    /// is the one the printer reports, or — for a printer reporting none — the
    /// one the print's file sets where it is.
    async fn open_bounded_intervention(
        &self,
        print_id: PrintId,
        action: &PrintAction,
        issued: &Issued,
        prior: Prior<'_>,
        applied_at: Timestamp,
    ) -> Result<Option<Intervention>, CoreError> {
        let snapshot = prior.snapshot;
        let (Some((adjustable, applied_value)), Some(duration_s)) =
            (adjustment(action), duration_of(action))
        else {
            return Ok(None);
        };
        let mut superseded = self.stores().actions.active_interventions(print_id).await?;
        superseded.retain(|held| held.adjustable == adjustable);
        superseded.sort_by_key(|held| held.applied_at);
        // A printer that reports no part-cooling fan is put back to the speed
        // the print's file sets where it is.
        let file_fan = if adjustable == Adjustable::Fan && superseded.is_empty() {
            self.file_fan_now(print_id).await
        } else {
            None
        };
        let prior_value = superseded.first().map_or_else(
            || match (adjustable, prior.chamber_fan) {
                (Adjustable::ChamberFan, ChamberFanMode::Percent { percent }) => Some(percent),
                (Adjustable::ChamberFan, ChamberFanMode::Automatic) => None,
                // A printer that reports no speed is put back to the one in
                // force through this program, a print's own being 100%.
                (Adjustable::Feedrate, _) => snapshot
                    .and_then(|taken| reported_value(taken, adjustable))
                    .or(Some(prior.speed)),
                (Adjustable::Fan, _) => snapshot
                    .and_then(|taken| reported_value(taken, adjustable))
                    .or(file_fan),
                _ => snapshot.and_then(|taken| reported_value(taken, adjustable)),
            },
            |earliest| earliest.prior_value,
        );
        let expires_at =
            plus_seconds(applied_at, duration_s).map_err(|error| CoreError::Unrepresentable {
                detail: error.to_string(),
            })?;
        let opened = self
            .stores()
            .actions
            .open_intervention(
                issued.record.id,
                adjustable,
                prior_value,
                applied_value,
                applied_at,
                expires_at,
            )
            .await?;
        self.count_down(&opened);
        self.tag_intervention(print_id, adjustable, opened.id);
        for earlier in superseded {
            self.stores()
                .actions
                .settle_intervention(
                    earlier.id,
                    InterventionOutcome::Superseded { by: opened.id },
                )
                .await?;
            self.stop_counting_down(earlier.id);
        }
        Ok(Some(opened))
    }
}
