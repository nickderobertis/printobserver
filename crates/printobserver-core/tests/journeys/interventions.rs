//! A bounded intervention lives its whole life correctly.
//!
//! The corpus is driven through the real core against fakes that record the
//! order of every call. Expiry is driven by **advancing the clock alone** —
//! calling no expiry method and issuing no action — because a bounded
//! intervention expires on its own and nothing has to ask it to.

use printobserver_core::store::StoreError;
use printobserver_core::{
    Actor, HoldChange, HoldOutcome, Intervention, InterventionOutcome, PolicyDecision, PrintAction,
    RejectionReason,
};
use printobserver_printer_api::{Adjustable, PrinterState};
use printobserver_printer_api::{FAN_PERCENT_RANGE, FEEDRATE_FACTOR_RANGE};
use printobserver_types::{PrintId, Range, Reported};

use crate::fakes::StoreMethod;
use crate::journal::Call;
use crate::world::{World, agent_actor, assert_same};

/// How long every bounded adjustment in this corpus stands for.
const DURATION_S: i64 = 60;

/// Ask for one bounded fan change, and answer the intervention it opened.
fn fan_change(world: &World, print_id: PrintId, percent: f64, duration_s: i64) -> Intervention {
    world
        .request(
            print_id,
            PrintAction::SetFanPercent {
                percent,
                duration_s: Some(duration_s),
                reason: "cooling the overhang".to_owned(),
                actor: Actor::Operator,
            },
        )
        .expect("the request is recorded")
        .intervention
        .expect("the adjustment opened an intervention")
}

/// An accepted adjustment reads the snapshot before it acts, and keeps what it
/// read as the value expiry will put back.
#[test]
fn an_accepted_adjustment_reads_the_snapshot_before_it_acts() {
    let world = World::new();
    let print = world.open_print(7);
    world.printer.reports_state(PrinterState::Printing);
    world.journal.clear();

    let intervention = world
        .request(
            print.id,
            PrintAction::SetFanPercent {
                percent: 80.0,
                duration_s: Some(DURATION_S),
                reason: "cooling the overhang".to_owned(),
                actor: Actor::Operator,
            },
        )
        .expect("the request is recorded")
        .intervention
        .expect("it opened an intervention");

    let read = world
        .journal
        .position(&Call::Snapshot)
        .expect("the printer was read");
    let acted = world
        .journal
        .position(&Call::SetFanPercent(80.0))
        .expect("the printer was acted on");
    assert!(
        read < acted,
        "the adjustment acted before it read the printer"
    );
    assert_eq!(intervention.prior_value, Some(40.0));
    assert_same(intervention.applied_value, 80.0);
    assert_eq!(intervention.outcome, InterventionOutcome::StillActive);
    world.journal.assert_no_violations();
}

/// An intervention expires with nothing asking it to, and puts the value back.
#[test]
fn an_intervention_expires_on_the_clock_alone_and_restores_the_prior_value() {
    let world = World::new();
    let print = world.open_print(7);
    world.printer.reports_state(PrinterState::Printing);
    let intervention = fan_change(&world, print.id, 80.0, DURATION_S);
    world.journal.clear();

    world.clock.advance(DURATION_S + 1);

    world.wait_until("the intervention settles", || {
        world
            .store
            .intervention(intervention.id)
            .is_some_and(|held| held.outcome != InterventionOutcome::StillActive)
    });

    assert_eq!(
        world.journal.printer_actions(),
        vec![Call::SetFanPercent(40.0)],
        "the prior value did not go back"
    );
    let decided = world
        .journal
        .position(&Call::RecordAction(PolicyDecision::Accepted))
        .expect("the restoration was decided");
    let acted = world
        .journal
        .position(&Call::SetFanPercent(40.0))
        .expect("the restoration reached the printer");
    assert!(
        decided < acted,
        "the restoration acted before it was decided"
    );

    let settled = world
        .store
        .intervention(intervention.id)
        .expect("the intervention reads back");
    assert_eq!(settled.outcome, InterventionOutcome::Restored);
    assert!(settled.restored_at.is_some());
    world.journal.assert_no_violations();
}

/// A prior value outside the bounds now in force is rejected, not written.
#[test]
fn a_prior_value_outside_the_current_bounds_is_rejected_and_recorded() {
    let world = World::new();
    let print = world.open_print(7);
    let mut snapshot = crate::fakes::printer_snapshot(PrinterState::Printing);
    // Plausible for the printer to report, and outside what any actor may ask
    // for: the two are different contracts and are never substituted.
    snapshot.feedrate_factor = Some(Reported::new(5.0, FEEDRATE_FACTOR_RANGE));
    world.printer.reports(snapshot);

    let intervention = world
        .request(
            print.id,
            PrintAction::SetFeedrateFactor {
                factor: 1.5,
                duration_s: Some(DURATION_S),
                reason: "slowing for the bridge".to_owned(),
                actor: Actor::Operator,
            },
        )
        .expect("the request is recorded")
        .intervention
        .expect("it opened an intervention");
    assert_eq!(intervention.prior_value, Some(5.0));
    world.journal.clear();

    world.clock.advance(DURATION_S + 1);
    world.wait_until("the intervention settles", || {
        world
            .store
            .intervention(intervention.id)
            .is_some_and(|held| held.outcome != InterventionOutcome::StillActive)
    });

    assert_eq!(
        world.journal.printer_actions(),
        Vec::new(),
        "an out-of-bounds restoring value reached the printer"
    );
    let rejection = PolicyDecision::Rejected(RejectionReason::OutOfBounds {
        adjustable: Adjustable::Feedrate,
        requested: 5.0,
        allowed: Range::new(0.5, 2.0),
    });
    assert!(
        world
            .journal
            .position(&Call::RecordAction(rejection))
            .is_some(),
        "the refused restoration was not recorded"
    );
    let settled = world
        .store
        .intervention(intervention.id)
        .expect("the intervention reads back");
    assert!(
        matches!(settled.outcome, InterventionOutcome::RestoreFailed { .. }),
        "the outcome was {:?}",
        settled.outcome
    );
    assert_same(settled.applied_value, 1.5);
    assert_eq!(settled.prior_value, Some(5.0));
    world.journal.assert_no_violations();
}

/// An intervention whose prior value the printer did not report restores nothing.
#[test]
fn an_intervention_with_no_prior_value_restores_nothing_and_says_so() {
    let world = World::new();
    let print = world.open_print(7);
    let mut snapshot = crate::fakes::printer_snapshot(PrinterState::Printing);
    snapshot.fan_percent = None;
    world.printer.reports(snapshot);

    let intervention = world
        .request(
            print.id,
            PrintAction::SetFanPercent {
                percent: 80.0,
                duration_s: Some(DURATION_S),
                reason: "cooling the overhang".to_owned(),
                actor: Actor::Operator,
            },
        )
        .expect("the request is recorded")
        .intervention
        .expect("it opened an intervention");
    assert_eq!(intervention.prior_value, None);
    world.journal.clear();

    world.clock.advance(DURATION_S + 1);
    world.wait_until("the intervention settles", || {
        world
            .store
            .intervention(intervention.id)
            .is_some_and(|held| held.outcome != InterventionOutcome::StillActive)
    });

    assert_eq!(
        world.journal.printer_actions(),
        Vec::new(),
        "a guessed default was written onto the machine"
    );
    assert_eq!(
        world
            .store
            .intervention(intervention.id)
            .expect("it reads back")
            .outcome,
        InterventionOutcome::RestoreUnavailable
    );
    world.journal.assert_no_violations();
}

/// An adjustable changed again before expiry supersedes rather than stacks, and
/// carries the earlier prior value forward so restoring reaches where it began.
#[test]
fn a_second_change_supersedes_the_first_and_carries_its_prior_value_forward() {
    let world = World::new();
    let print = world.open_print(7);
    world.printer.reports_state(PrinterState::Printing);

    let first = world
        .request(
            print.id,
            PrintAction::SetFanPercent {
                percent: 80.0,
                duration_s: Some(600),
                reason: "cooling the overhang".to_owned(),
                actor: Actor::Operator,
            },
        )
        .expect("the first request")
        .intervention
        .expect("it opened an intervention");
    assert_eq!(first.prior_value, Some(40.0));

    // The machine now reports what the first change put on it, which is what a
    // second change would capture if it did not carry the earlier value forward.
    let mut snapshot = crate::fakes::printer_snapshot(PrinterState::Printing);
    snapshot.fan_percent = Some(Reported::new(80.0, FAN_PERCENT_RANGE));
    world.printer.reports(snapshot);

    let second = world
        .request(
            print.id,
            PrintAction::SetFanPercent {
                percent: 60.0,
                duration_s: Some(DURATION_S),
                reason: "a little less".to_owned(),
                actor: Actor::Operator,
            },
        )
        .expect("the second request")
        .intervention
        .expect("it opened an intervention");

    assert_eq!(
        world
            .store
            .intervention(first.id)
            .expect("the first reads back")
            .outcome,
        InterventionOutcome::Superseded { by: second.id }
    );
    assert_eq!(
        second.prior_value,
        Some(40.0),
        "the later intervention did not carry the earlier's prior value forward"
    );

    world.journal.clear();
    world.clock.advance(DURATION_S + 1);
    world.wait_until("the second intervention settles", || {
        world
            .store
            .intervention(second.id)
            .is_some_and(|held| held.outcome != InterventionOutcome::StillActive)
    });

    assert_eq!(
        world.journal.printer_actions(),
        vec![Call::SetFanPercent(40.0)],
        "restoring did not reach the value the print started from"
    );
    assert_eq!(
        world
            .store
            .intervention(second.id)
            .expect("it reads back")
            .outcome,
        InterventionOutcome::Restored
    );
    world.journal.assert_no_violations();
}

/// One intervention several expiries reach at once — the driver's sweep, a
/// print's close-out and a start's reconciliation each can — is put back once:
/// the machine is told the prior value a single time, and every one of them
/// answers the outcome that won.
#[test]
fn an_intervention_several_expiries_reach_at_once_is_put_back_once() {
    const EXPIRIES: usize = 8;
    let world = World::new();
    let print = world.open_print(7);
    world.printer.reports_state(PrinterState::Printing);
    let intervention = fan_change(&world, print.id, 80.0, DURATION_S);
    world.journal.clear();

    let together = std::sync::Barrier::new(EXPIRIES);
    let outcomes: Vec<InterventionOutcome> = std::thread::scope(|scope| {
        let running: Vec<_> = (0..EXPIRIES)
            .map(|_| {
                scope.spawn(|| {
                    together.wait();
                    printobserver_core::block_on(world.core.expire_intervention(&intervention))
                        .expect("the expiry settles")
                })
            })
            .collect();
        running
            .into_iter()
            .map(|expiry| expiry.join().expect("the expiry ran"))
            .collect()
    });

    assert_eq!(
        world.journal.printer_actions(),
        vec![Call::SetFanPercent(40.0)],
        "the prior value was put back more than once"
    );
    assert!(
        outcomes
            .iter()
            .all(|outcome| *outcome == InterventionOutcome::Restored),
        "an expiry answered an outcome other than the one that won: {outcomes:?}"
    );
    world.journal.assert_no_violations();
}

/// A bounded chamber fan speed over fans that ran on their own expires on the
/// clock alone and hands them back to the firmware; one over a speed held
/// before it puts that speed back.
#[test]
fn a_chamber_fan_speed_expires_back_to_the_mode_that_stood_before_it() {
    use printobserver_printer_api::ChamberFanMode;
    let world = World::new();
    let print = world.open_print(7);
    world.printer.reports_state(PrinterState::Printing);
    let ask = |percent: f64, duration_s: Option<i64>| {
        world
            .request(
                print.id,
                PrintAction::SetChamberFan {
                    percent,
                    duration_s,
                    reason: "the chamber runs hot".to_owned(),
                    actor: Actor::Operator,
                },
            )
            .expect("the request is recorded")
            .intervention
    };
    let automatic = ask(60.0, Some(DURATION_S)).expect("a bounded speed opened one");
    assert_eq!(automatic.prior_value, None);
    world.journal.clear();
    world.clock.advance(DURATION_S + 1);
    world.wait_until("the speed over automatic fans settles", || {
        world
            .store
            .intervention(automatic.id)
            .is_some_and(|held| held.outcome != InterventionOutcome::StillActive)
    });
    assert_eq!(
        world
            .store
            .intervention(automatic.id)
            .map(|held| held.outcome),
        Some(InterventionOutcome::Restored)
    );
    assert_eq!(
        world.journal.printer_actions(),
        vec![Call::SetChamberFan(ChamberFanMode::Automatic)],
        "the fans were not handed back to the firmware"
    );

    assert!(ask(30.0, None).is_none(), "an unbounded speed opened one");
    let over_a_speed = ask(70.0, Some(DURATION_S)).expect("a bounded speed opened one");
    assert_eq!(over_a_speed.prior_value, Some(30.0));
    world.journal.clear();
    world.clock.advance(DURATION_S + 1);
    world.wait_until("the speed over a held speed settles", || {
        world
            .store
            .intervention(over_a_speed.id)
            .is_some_and(|held| held.outcome != InterventionOutcome::StillActive)
    });
    assert_eq!(
        world.journal.printer_actions(),
        vec![Call::SetChamberFan(ChamberFanMode::Percent {
            percent: 30.0
        })],
        "the speed held before was not put back"
    );
}

/// Have the operator keep the part fan, or release it.
fn hold_the_fan(world: &World, print_id: PrintId, change: HoldChange) {
    let recorded = printobserver_core::block_on(world.core.hold_setting(
        print_id,
        &Actor::Operator,
        Adjustable::Fan,
        change,
        "the operator wants it left".to_owned(),
    ))
    .expect("the hold is recorded");
    assert!(matches!(recorded, HoldOutcome::Recorded(_)), "{recorded:?}");
}

/// A hold whose store could not end the agent's timed change is recorded all
/// the same, and that change still puts nothing back: its own expiry settles it
/// as held while the setting is kept, and a release settles it first.
#[test]
fn a_hold_that_could_not_end_the_agents_change_still_puts_nothing_back() {
    for released in [false, true] {
        let world = World::new();
        let print = world.open_print(7);
        world.printer.reports_state(PrinterState::Printing);
        let changed = world
            .request(
                print.id,
                PrintAction::SetFanPercent {
                    percent: 80.0,
                    duration_s: Some(DURATION_S),
                    reason: "cooling the overhang".to_owned(),
                    actor: agent_actor(print.id),
                },
            )
            .expect("the request is recorded")
            .intervention
            .expect("the adjustment opened an intervention");
        let outcome = || {
            world
                .store
                .intervention(changed.id)
                .expect("the intervention reads back")
                .outcome
        };
        world.store.fails(
            StoreMethod::SettleIntervention,
            StoreError::Database {
                detail: "the disk is full".to_owned(),
            },
        );
        hold_the_fan(&world, print.id, HoldChange::Keep);
        assert_eq!(outcome(), InterventionOutcome::StillActive);
        world.journal.clear();

        world.store.recovers(StoreMethod::SettleIntervention);
        if released {
            hold_the_fan(&world, print.id, HoldChange::Release);
            assert_eq!(outcome(), InterventionOutcome::HeldByOperator);
        }
        world.clock.advance(DURATION_S + 1);
        world.wait_until("the change is settled as held", || {
            outcome() == InterventionOutcome::HeldByOperator
        });
        assert_eq!(world.journal.printer_actions(), vec![], "{released}");
    }
}
