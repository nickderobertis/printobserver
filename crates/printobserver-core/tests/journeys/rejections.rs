//! Every rejection policy can make is reached, changes nothing, and is recorded.
//!
//! The walk is over every rejected variant the contracts declare rather than
//! over a list kept here, so a rejection added there cannot go unproven. What
//! is asserted **beside** the printer port depends on how the rejection was
//! reached, and the two paths are stated apart because an absence that holds on
//! one does not hold on the other: a rejection reached by a direct action
//! request touches no other port at all, while one reached while an event is
//! being handled necessarily follows the loop's own append, image record and
//! turn — none of which the rejection undoes.
//!
//! The absence asserted unconditionally is at the printer port's **action**
//! methods rather than at every port or every method. Persisting a rejection is
//! itself a store write and deciding may itself be a printer read: what is owed
//! is a printer that was not acted on.

use std::collections::BTreeMap;

use printobserver_core::{
    AcknowledgementDisposition, ActionKind, Actor, ActorClass, HoldChange, HoldOutcome,
    InterventionId, PolicyDecision, PrintAction, PrintOutcome, PrintRecord, RejectionReason,
    block_on, changes_the_machine,
};
use printobserver_core::{
    ActionExecutedPayload, ActionRejectedPayload, ActionRequestedPayload, AgentAssessmentPayload,
    ExecutionOutcome,
};
use printobserver_printer_api::{Adjustable, PrinterState};
use printobserver_supervisor_api::SupervisionSessionOpenedPayload;
use printobserver_types::{EventId, EventPayload as _, PrintId, Range};

use crate::action_vocabulary::{action_for, state_for};
use crate::journal::{Call, Port};
use crate::source::{crate_dir, enum_variant_names, parse, read};
use crate::world::{
    ACTION_KINDS, World, agent_actor, alert_kind, failure_alert_with_image, permissive_envelope,
};

/// One rejection driven by a direct action request.
struct Refused {
    /// The decision that was recorded.
    decision: PolicyDecision,
    /// Every write the store received for that request.
    writes: Vec<Call>,
    /// Every action call the printer received.
    actions: Vec<Call>,
    /// Every call the vision port received.
    vision: Vec<Call>,
    /// Every call the supervising agent's harness received.
    supervisor: Vec<Call>,
}

/// The world one rejected variant is reached in: an envelope granting the
/// agent nothing, or pacing it, for the two the envelope makes.
fn world_for(reason: &RejectionReason) -> World {
    match reason {
        RejectionReason::ActorMayNotRequest { .. } => {
            let mut envelope = permissive_envelope();
            let mut actions = BTreeMap::new();
            actions.insert(ActorClass::Operator, ACTION_KINDS.to_vec());
            actions.insert(ActorClass::Agent, Vec::new());
            envelope.actions = actions;
            World::with_envelope(envelope)
        }
        RejectionReason::MinIntervalNotElapsed { .. } => {
            let mut envelope = permissive_envelope();
            envelope.agent_min_interval_s = 300;
            World::with_envelope(envelope)
        }
        _ => World::new(),
    }
}

/// Drive one rejected variant by a direct action request.
fn refuse(reason: &RejectionReason) -> Refused {
    let world = world_for(reason);
    let print = world.open_print(7);
    world.printer.reports_state(PrinterState::Printing);

    let action = match reason {
        RejectionReason::OutOfBounds { .. } => PrintAction::SetFeedrateFactor {
            factor: 5.0,
            duration_s: Some(60),
            reason: "far too fast".to_owned(),
            actor: Actor::Operator,
        },
        RejectionReason::ActorMayNotRequest { .. } => PrintAction::Pause {
            reason: "the agent is not permitted this".to_owned(),
            actor: agent_actor(print.id),
        },
        RejectionReason::HeldByOperator { adjustable } => {
            slowed_while_kept(&world, print.id, *adjustable)
        }
        RejectionReason::NoActivePrint => PrintAction::Pause {
            reason: "against a print nothing holds".to_owned(),
            actor: Actor::Operator,
        },
        RejectionReason::InvalidFromState { .. } => {
            world.printer.reports_state(PrinterState::Operational);
            PrintAction::Pause {
                reason: "there is nothing to pause".to_owned(),
                actor: Actor::Operator,
            }
        }
        RejectionReason::MinIntervalNotElapsed { .. } => {
            let first = PrintAction::Pause {
                reason: "the agent's first action".to_owned(),
                actor: agent_actor(print.id),
            };
            let accepted = world
                .request(print.id, first)
                .expect("the first request is recorded");
            assert_eq!(accepted.record.decision, PolicyDecision::Accepted);
            world.printer.reports_state(PrinterState::Paused);
            PrintAction::Resume {
                user_approved: false,
                reason: "the agent's second action, too soon".to_owned(),
                actor: agent_actor(print.id),
            }
        }
        RejectionReason::UnsupportedAdjustable { .. } => PrintAction::SetToolTargetC {
            tool: 1,
            target_c: 200.0,
            duration_s: Some(60),
            reason: "this printer has no second tool".to_owned(),
            actor: Actor::Operator,
        },
        RejectionReason::PrintAlreadyEnded
        | RejectionReason::PrintStillActive { .. }
        | RejectionReason::InterventionStillActive { .. } => refused_close(&world, &print, reason),
        RejectionReason::InsufficientFilament { .. }
        | RejectionReason::UnverifiedSpool { .. }
        | RejectionReason::AnalysisUnavailable { .. }
        | RejectionReason::MaterialRefused { .. }
        | RejectionReason::SheetRefused { .. }
        | RejectionReason::SheetNotDeclared
        | RejectionReason::SpoolRefused { .. } => {
            unreachable!("{reason:?} is the filament ledger's, which this walk does not drive")
        }
        RejectionReason::CameraCheckRefused { .. } => {
            unreachable!(
                "{reason:?} reads a camera check the server records, which the command-line \
                 journeys drive through a running server"
            )
        }
        RejectionReason::PrintNotResumable { .. } => {
            unreachable!("{reason:?} follows a recovery, which this walk does not drive")
        }
        RejectionReason::PlannedChangeWaiting { .. } => {
            unreachable!("{reason:?} needs a print waiting at a planned change")
        }
        RejectionReason::PrinterStopWaiting { .. }
        | RejectionReason::PauseAlreadyPending
        | RejectionReason::ContinueAtPrinter { .. }
        | RejectionReason::PauseStateChanging { .. }
        | RejectionReason::ResumeNotApproved { .. }
        | RejectionReason::NozzleNotReady { .. } => {
            unreachable!("{reason:?} is driven by the server's printer-stop journeys")
        }
    };

    let against = match reason {
        RejectionReason::NoActivePrint => PrintId::new(),
        _ => print.id,
    };
    world.journal.clear();
    let outcome = world
        .request(against, action)
        .expect("the request is recorded");
    world.journal.assert_no_violations();
    Refused {
        decision: outcome.record.decision.clone(),
        writes: world.journal.store_writes(),
        actions: world.journal.printer_actions(),
        vision: world.journal.at(Port::Vision),
        supervisor: world.journal.at(Port::Supervisor),
    }
}

/// The agent slowing the walk's print, its speed kept by the operator first.
fn slowed_while_kept(world: &World, print_id: PrintId, setting: Adjustable) -> PrintAction {
    keep(world, print_id, setting);
    PrintAction::SetFeedrateFactor {
        factor: 0.8,
        duration_s: Some(60),
        reason: "the operator keeps the speed".to_owned(),
        actor: agent_actor(print_id),
    }
}

/// Have the operator keep one setting of the walk's print.
fn keep(world: &World, print_id: PrintId, setting: Adjustable) {
    let kept = block_on(world.core.hold_setting(
        print_id,
        &Actor::Operator,
        setting,
        HoldChange::Keep,
        "the operator wants it left".to_owned(),
    ))
    .expect("the hold is recorded");
    assert!(matches!(kept, HoldOutcome::Recorded(_)), "{kept:?}");
}

/// The close one of the three rejections of a close is reached by, with the
/// world put where that rejection is: the record ended, the printer still
/// running its file, or an adjustment of it still standing.
fn refused_close(world: &World, print: &PrintRecord, reason: &RejectionReason) -> PrintAction {
    match reason {
        RejectionReason::PrintAlreadyEnded => {
            block_on(printobserver_core::store::PrintStore::end_print(
                world.store.as_ref(),
                print.id,
                PrinterState::Operational,
                print.opened_at,
                "a read found it over".to_owned(),
            ))
            .expect("the store ends the print");
            closing("against a record that already ended")
        }
        RejectionReason::InterventionStillActive { .. } => {
            let adjusted = world
                .request(
                    print.id,
                    PrintAction::SetFanPercent {
                        percent: 40.0,
                        duration_s: Some(600),
                        reason: "an adjustment still standing".to_owned(),
                        actor: Actor::Operator,
                    },
                )
                .expect("the adjustment is recorded");
            assert!(
                adjusted.intervention.is_some(),
                "the adjustment opened none"
            );
            world
                .printer
                .reports_job(Some("benchy.gcode"), PrinterState::Operational);
            closing("while an adjustment of it still stands")
        }
        _ => closing("while the printer still runs the record's file"),
    }
}

/// An operator's close of the walk's print, for one reason.
fn closing(reason: &str) -> PrintAction {
    PrintAction::ClosePrint {
        outcome: PrintOutcome::Interrupted,
        reason: reason.to_owned(),
        actor: Actor::Operator,
    }
}

/// One stated rejection as it was reached: a close refused for a standing
/// intervention names the one the walk opened, whose identifier the store
/// minted, so the stated one takes it from the decision when the variant is
/// the one stated.
fn as_reached(stated: RejectionReason, decision: &PolicyDecision) -> RejectionReason {
    match (stated, decision) {
        (
            RejectionReason::InterventionStillActive { .. },
            PolicyDecision::Rejected(RejectionReason::InterventionStillActive { intervention_id }),
        ) => RejectionReason::InterventionStillActive {
            intervention_id: *intervention_id,
        },
        (stated, _) => stated,
    }
}

/// The rejections the filament ledger declares, which this walk does not
/// drive because they are not reached as it reaches the others: the six a
/// start's filament, material and sheet checks make are written down beside
/// the check itself, and
/// `spool_refused` answers a spool command rather than a print action. Each is
/// walked by the journeys of its own path — `preflight` and `spool_commands` —
/// which assert the printer is never asked and the refusal is recorded. And
/// `print_not_resumable` is reached only after a recovery action moved the
/// printer under a paused print, which the server's recovery journeys drive
/// against the virtual printer and assert the resume reaches nothing; and
/// `planned_change_waiting` only while a print waits at a change its G-code
/// plans, which the `planned_changes` journeys reach for every actor class and
/// every action it refuses. `camera_check_refused` reads a camera check only a
/// running server records, so the command-line journeys of `check-camera`
/// drive each of its three objections against one. The five a printer stop and
/// `OctoPrint`'s own pause make — `printer_stop_waiting`,
/// `pause_already_pending`, `continue_at_printer`, `pause_state_changing` and
/// `resume_not_approved` — read what the printer's terminal and `OctoPrint`'s
/// job say, which the server's printer-stop journeys drive through the
/// scripted `OctoPrint` and assert the refused request reaches nothing; and
/// `nozzle_not_ready` reads the nozzle and what the host sends around a pause,
/// which the server's resume-restore journeys drive the same way.
const DECLARED_AHEAD_OF_THEIR_PRODUCER: [&str; 16] = [
    "InsufficientFilament",
    "UnverifiedSpool",
    "AnalysisUnavailable",
    "MaterialRefused",
    "SheetRefused",
    "SheetNotDeclared",
    "CameraCheckRefused",
    "SpoolRefused",
    "PrintNotResumable",
    "PlannedChangeWaiting",
    "PrinterStopWaiting",
    "PauseAlreadyPending",
    "ContinueAtPrinter",
    "PauseStateChanging",
    "ResumeNotApproved",
    "NozzleNotReady",
];

/// Every rejected variant the contracts declare, each built to be reached.
fn stated_rejections() -> Vec<RejectionReason> {
    vec![
        RejectionReason::OutOfBounds {
            adjustable: Adjustable::Feedrate,
            requested: 5.0,
            allowed: Range::new(0.5, 2.0),
        },
        RejectionReason::ActorMayNotRequest {
            actor_class: ActorClass::Agent,
            action: ActionKind::Pause,
        },
        RejectionReason::HeldByOperator {
            adjustable: Adjustable::Feedrate,
        },
        RejectionReason::NoActivePrint,
        RejectionReason::InvalidFromState {
            state: PrinterState::Operational,
        },
        RejectionReason::MinIntervalNotElapsed {
            interval_s: 300,
            since_last_s: 0,
        },
        RejectionReason::UnsupportedAdjustable {
            adjustable: Adjustable::ToolTarget { tool: 1 },
        },
        RejectionReason::PrintAlreadyEnded,
        RejectionReason::PrintStillActive {
            state: PrinterState::Printing,
        },
        RejectionReason::InterventionStillActive {
            intervention_id: InterventionId::new(),
        },
    ]
}

/// The walk produces every rejected variant the contracts declare.
#[test]
fn the_walk_produces_every_rejected_variant_the_contracts_declare() {
    let path = crate_dir("printobserver-core")
        .join("src")
        .join("records")
        .join("policy.rs");
    let every = enum_variant_names(&parse(&read(&path)), "RejectionReason");
    for ahead in DECLARED_AHEAD_OF_THEIR_PRODUCER {
        assert!(
            every.iter().any(|name| name == ahead),
            "{ahead} is excused from the walk and the vocabulary does not declare it"
        );
    }
    let declared: Vec<String> = every
        .into_iter()
        .filter(|name| !DECLARED_AHEAD_OF_THEIR_PRODUCER.contains(&name.as_str()))
        .collect();
    let produced: Vec<String> = stated_rejections()
        .iter()
        .map(|reason| {
            format!("{reason:?}")
                .split_whitespace()
                .next()
                .expect("a variant name")
                .trim_end_matches('{')
                .to_owned()
        })
        .collect();
    assert_eq!(
        produced, declared,
        "the walk has fallen behind the rejection vocabulary"
    );
}

/// Every rejection is reached, changes nothing, and is recorded distinguishably.
///
/// The printer's action methods receiving nothing is what establishes that a
/// request outside the bounds is **rejected rather than clamped**: a clamped
/// value would arrive here as a call.
#[test]
fn every_rejection_is_reached_and_changes_nothing_at_the_printer() {
    let mut decisions = Vec::new();
    for stated in stated_rejections() {
        let refused = refuse(&stated);
        let expected = as_reached(stated, &refused.decision);
        assert_eq!(
            refused.decision,
            PolicyDecision::Rejected(expected.clone()),
            "the recorded decision is not the rejection this fixture was built for"
        );
        assert_eq!(
            refused.actions,
            Vec::new(),
            "{expected:?} reached the printer's action methods"
        );
        assert_eq!(
            refused.vision,
            Vec::new(),
            "{expected:?} reached the vision port"
        );
        assert_eq!(
            refused.supervisor,
            Vec::new(),
            "{expected:?} reached the supervising agent"
        );
        assert_eq!(
            refused.writes,
            vec![
                Call::RecordAction(PolicyDecision::Rejected(expected.clone())),
                Call::AppendEvent(ActionRequestedPayload::kind()),
                Call::AppendEvent(ActionRejectedPayload::kind()),
            ],
            "{expected:?} wrote something beside the record of its own rejection and the \
             two events that put that rejection in the print's own history"
        );
        decisions.push(refused.decision);
    }
    let mut distinct = decisions.clone();
    distinct.dedup();
    assert_eq!(
        distinct.len(),
        decisions.len(),
        "two rejections are indistinguishable from one another"
    );
}

/// The out-of-bounds rejection carries the adjustable, the value and the range.
#[test]
fn the_out_of_bounds_rejection_reads_back_carrying_its_own_fields() {
    let world = World::new();
    let print = world.open_print(7);
    world.printer.reports_state(PrinterState::Printing);
    world
        .request(
            print.id,
            PrintAction::SetFeedrateFactor {
                factor: 5.0,
                duration_s: Some(60),
                reason: "far too fast".to_owned(),
                actor: Actor::Operator,
            },
        )
        .expect("the request is recorded");

    let records = world.store.action_records();
    assert_eq!(records.len(), 1);
    assert_eq!(
        records[0].decision,
        PolicyDecision::Rejected(RejectionReason::OutOfBounds {
            adjustable: Adjustable::Feedrate,
            requested: 5.0,
            allowed: Range::new(0.5, 2.0),
        })
    );
    assert_eq!(records[0].outcome, None);
    assert_eq!(records[0].executed_at, None);
}

/// A rejection reached while an event is handled undoes none of the loop's work.
#[test]
fn a_rejection_while_an_event_is_handled_leaves_the_loops_own_writes_standing() {
    let world = World::new();
    let print = world.open_print(7);
    world.printer.reports_state(PrinterState::Printing);
    world.agent.acts_with(PrintAction::SetFeedrateFactor {
        factor: 5.0,
        duration_s: Some(60),
        reason: "the agent asked for far too much".to_owned(),
        actor: agent_actor(print.id),
    });
    world.journal.clear();

    world
        .handle(failure_alert_with_image(7))
        .expect("the event is handled");

    // The agent's speed is held to its own floor of 60% beside the envelope's.
    let rejection = PolicyDecision::Rejected(RejectionReason::OutOfBounds {
        adjustable: Adjustable::Feedrate,
        requested: 5.0,
        allowed: Range::new(0.6, 2.0),
    });
    assert_eq!(
        world.journal.store_writes(),
        vec![
            Call::AppendEvent(alert_kind()),
            Call::PutImage,
            Call::RecordAction(rejection.clone()),
            Call::AppendEvent(ActionRequestedPayload::kind()),
            Call::AppendEvent(ActionRejectedPayload::kind()),
            Call::AppendEvent(SupervisionSessionOpenedPayload::kind()),
            Call::PutSession,
            Call::AppendEvent(AgentAssessmentPayload::kind()),
            // The turn acknowledged nothing by command, so its answer does.
            Call::RecordAction(PolicyDecision::Accepted),
            Call::RecordExecution(ExecutionOutcome::Succeeded),
            Call::AppendEvent(ActionRequestedPayload::kind()),
            Call::AppendEvent(ActionExecutedPayload::kind()),
        ],
        "the loop's own writes for the event, the record of the rejection and the answer's \
         acknowledgement, and nothing else"
    );
    assert_eq!(
        world.journal.printer_actions(),
        Vec::new(),
        "an adjustment reached the printer"
    );
    assert_eq!(
        world.store.action_records()[0].decision,
        rejection,
        "the rejection does not read back out of the store"
    );
    world.journal.assert_no_violations();
}

/// Once the agent's minimum interval has elapsed, its next action is accepted.
///
/// The interval bounds how often the agent may act, and nothing more: an agent
/// that waited is an agent that may act again.
#[test]
fn an_agent_action_after_its_minimum_interval_is_accepted() {
    let mut envelope = permissive_envelope();
    envelope.agent_min_interval_s = 300;
    let world = World::with_envelope(envelope);
    let print = world.open_print(7);
    world.printer.reports_state(PrinterState::Printing);

    world
        .request(
            print.id,
            PrintAction::Pause {
                reason: "the agent's first action".to_owned(),
                actor: agent_actor(print.id),
            },
        )
        .expect("the first request is recorded");

    world.clock.advance(301);
    world.printer.reports_state(PrinterState::Paused);
    let later = world
        .request(
            print.id,
            PrintAction::Resume {
                user_approved: false,
                reason: "the agent waited its interval out".to_owned(),
                actor: agent_actor(print.id),
            },
        )
        .expect("the later request is recorded");

    assert_eq!(later.record.decision, PolicyDecision::Accepted);
    assert!(world.journal.printer_actions().contains(&Call::Resume));
    world.journal.assert_no_violations();
}

/// An acknowledgement from the agent, with one disposition.
fn agent_acknowledgement(
    print_id: PrintId,
    disposition: AcknowledgementDisposition,
) -> PrintAction {
    PrintAction::AcknowledgeFailure {
        event_id: EventId::new(),
        disposition,
        reason: "spaghetti in the alert image; a person has to clear it".to_owned(),
        actor: agent_actor(print_id),
    }
}

/// The agent's minimum interval spaces out changes to the machine and nothing
/// else: an acknowledgement straight after the agent's own pause is accepted,
/// and it does not start the interval again for the next change.
#[test]
fn an_acknowledgement_neither_waits_on_the_interval_nor_restarts_it() {
    let mut envelope = permissive_envelope();
    envelope.agent_min_interval_s = 300;
    let world = World::with_envelope(envelope);
    let print = world.open_print(7);
    world.printer.reports_state(PrinterState::Printing);

    let paused = world
        .request(
            print.id,
            PrintAction::Pause {
                reason: "the agent saw spaghetti".to_owned(),
                actor: agent_actor(print.id),
            },
        )
        .expect("the pause is recorded");
    assert_eq!(paused.record.decision, PolicyDecision::Accepted);
    world.printer.reports_state(PrinterState::Paused);

    world.clock.advance(5);
    for disposition in [
        AcknowledgementDisposition::Continue,
        AcknowledgementDisposition::Watch,
        AcknowledgementDisposition::Stop,
    ] {
        let acknowledged = world
            .request(print.id, agent_acknowledgement(print.id, disposition))
            .expect("the acknowledgement is recorded");
        assert_eq!(
            acknowledged.record.decision,
            PolicyDecision::Accepted,
            "acknowledging with {disposition:?} waited on the interval the pause started"
        );
    }

    // 301 seconds after the pause, and 296 after the acknowledgements: only the
    // pause counts.
    world.clock.advance(296);
    let resumed = world
        .request(
            print.id,
            PrintAction::Resume {
                user_approved: false,
                reason: "the agent waited out the interval its pause started".to_owned(),
                actor: agent_actor(print.id),
            },
        )
        .expect("the resume is recorded");
    assert_eq!(
        resumed.record.decision,
        PolicyDecision::Accepted,
        "an acknowledgement started the interval again"
    );
    assert_eq!(
        world.journal.printer_actions(),
        vec![Call::Pause, Call::Resume],
        "an acknowledgement reached the printer"
    );
    world.journal.assert_no_violations();
}

/// Every action that changes the machine but a pause still waits on the
/// interval an agent's earlier change started, and still starts it again
/// itself.
#[test]
fn every_change_to_the_machine_still_waits_on_the_interval_and_restarts_it() {
    for kind in ACTION_KINDS {
        if !changes_the_machine(kind) || kind == ActionKind::Pause {
            continue;
        }
        let mut envelope = permissive_envelope();
        envelope.agent_min_interval_s = 300;
        let world = World::with_envelope(envelope);
        let print = world.open_print(7);
        world.printer.reports_state(PrinterState::Printing);
        crate::action_vocabulary::sliced_at_the_walks_nozzle(&world);
        world
            .request(
                print.id,
                PrintAction::Pause {
                    reason: "the agent's first change".to_owned(),
                    actor: agent_actor(print.id),
                },
            )
            .expect("the pause is recorded");

        world.clock.advance(5);
        world.printer.reports_state(state_for(kind));
        let early = world
            .request(print.id, action_for(kind, agent_actor(print.id)))
            .expect("the early request is recorded");
        assert_eq!(
            early.record.decision,
            PolicyDecision::Rejected(RejectionReason::MinIntervalNotElapsed {
                interval_s: 300,
                since_last_s: 5,
            }),
            "{kind:?} did not wait on the interval"
        );

        world.clock.advance(296);
        let waited = world
            .request(print.id, action_for(kind, agent_actor(print.id)))
            .expect("the later request is recorded");
        assert_eq!(
            waited.record.decision,
            PolicyDecision::Accepted,
            "{kind:?} was refused after the interval elapsed"
        );

        world.clock.advance(5);
        let after = world
            .request(print.id, action_for(kind, agent_actor(print.id)))
            .expect("the request after it is recorded");
        assert_eq!(
            after.record.decision,
            PolicyDecision::Rejected(RejectionReason::MinIntervalNotElapsed {
                interval_s: 300,
                since_last_s: 5,
            }),
            "{kind:?} did not start the interval again"
        );
        world.journal.assert_no_violations();
    }
}
