//! A print carrying on from a planned change and from its agent's pause,
//! through the real server.
//!
//! The server is the real composition over the durable store, its printer
//! watch and its scheduled checks running on their own clocks against a
//! recording machine that holds the committed two-change file and remembers
//! every command it is sent. The journey is the 29 November two-colour print's:
//! the job stands still at a planned change while a person loads the next
//! colour and carries on well inside the change's reach; then the agent pauses
//! the print, and a person resumes it at the machine, outside this program.
//! What the server made of it is read back from its own history and from the
//! turns the agent was handed.

use core::time::Duration;

use printobserver_printer_api::PrinterState;
use printobserver_supervisor_api::TurnRequest;
use printobserver_types::serde_json::{Value, json};
use printobserver_types::{PrintId, Timestamp};

use crate::agent::{StandInAgent, session_of};
use crate::binding::{agent, sent};
use crate::ledger_restarts::{FILE, look_at_the_job};
use crate::printer::{Call, RecordingPrinter};
use crate::world::{World, presenting};

/// The committed file: a change to red at layer 3 and to blue at layer 5.
const TWO_COLOUR: &str =
    include_str!("../../../printobserver-core/tests/fixtures/planned-changes/two-colour.gcode");

/// How often the printer watch reads the machine here.
const POLL: Duration = Duration::from_millis(100);

/// How often a print is checked on the schedule here.
const INTERVAL: Duration = Duration::from_secs(3);

/// How soon after the machine carries on the server must have seen it: a few
/// of the watch's reads, and far inside one scheduled interval.
const PROMPTLY: Duration = Duration::from_secs(1);

/// How long a journey waits for something the server does on its own.
const PATIENCE: Duration = Duration::from_secs(20);

/// How far a resumption's timestamps may stand apart from the scheduler's own
/// clock: the write of one event, and the read of the job before it.
const SLACK: Duration = Duration::from_millis(150);

/// The offset just past the first `M600` line: where the host stands once it
/// has sent the change and the firmware holds the print there.
fn at_the_change() -> i64 {
    let mut at = 0;
    for line in TWO_COLOUR.split_inclusive('\n') {
        at += line.len();
        if line.trim_end() == "M600" {
            return i64::try_from(at).expect("a small offset");
        }
    }
    panic!("the file plans no change");
}

/// The print's events of one kind, oldest first, read through the API.
async fn history_of(world: &World, print_id: PrintId, kind: &str) -> Vec<Value> {
    let (status, answer) = world
        .get(&format!(
            "{}?limit=500",
            world.operation_url("/v1/prints/{print_id}/history", print_id)
        ))
        .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    let mut events: Vec<Value> = answer["events"]
        .as_array()
        .expect("a history answers its events")
        .iter()
        .filter(|event| event["kind"] == json!(kind))
        .cloned()
        .collect();
    events.reverse();
    events
}

/// Wait until the print's history holds `count` events of one kind, inside
/// `within`.
async fn recorded(
    world: &World,
    print_id: PrintId,
    kind: &str,
    count: usize,
    within: Duration,
) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let events = history_of(world, print_id, kind).await;
        if events.len() >= count {
            return events;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the history held {} {kind} after {within:?}, not {count}",
            events.len()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Wait until the agent has been handed `count` turns, inside `within`.
async fn turns(world: &World, count: usize, within: Duration) -> Vec<TurnRequest> {
    let deadline = tokio::time::Instant::now() + within;
    loop {
        let turns = world.agent.turns();
        if turns.len() >= count {
            return turns;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the agent was handed {} turns after {within:?}, not {count}",
            turns.len()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// When an event was received.
fn received(event: &Value) -> Timestamp {
    event["received_at"]
        .as_str()
        .and_then(|at| at.parse().ok())
        .expect("an event says when it was received")
}

/// How long after `earlier` `later` is, never less than nothing.
fn between(earlier: Timestamp, later: Timestamp) -> Duration {
    (*later.as_utc() - *earlier.as_utc())
        .to_std()
        .unwrap_or_default()
}

/// A server watching a print of the two-colour file, running short of its
/// first change, whose index its first context read has built.
async fn printing_short_of_the_change() -> (World, PrintId) {
    let printer = RecordingPrinter::printing();
    printer.holds_gcode(FILE, TWO_COLOUR.as_bytes());
    printer.runs_job(FILE, PrinterState::Printing, Some(900));
    printer.at_byte(at_the_change() - 200);
    let world = World::tuned(
        printer,
        StandInAgent::new(),
        |_| {},
        |config| {
            config.printer_poll = POLL;
            config.observation_interval = INTERVAL;
        },
        |stores| stores,
    )
    .await;
    let listing = look_at_the_job(&world).await;
    let print_id: PrintId = listing["active"]
        .as_str()
        .and_then(|id| id.parse().ok())
        .expect("the running job is a print");
    let (status, context) = world
        .get(&world.operation_url("/v1/prints/{print_id}/context", print_id))
        .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{context}");
    assert_eq!(
        context["context"]["slicer"]["next_change"]["number"],
        json!(1),
        "{context}"
    );
    (world, print_id)
}

/// The job reaches the first change and stands still there through a
/// person's change of spool, the host reporting it printing all the while as
/// `OctoPrint` does through the firmware's own wait at an `M600`.
async fn waits_at_the_change(world: &World, print_id: PrintId) {
    world.printer.at_byte(at_the_change());
    recorded(
        world,
        print_id,
        "filament_change_planned_reached",
        1,
        PATIENCE,
    )
    .await;
    tokio::time::sleep(POLL * 5).await;
}

/// The resumed job runs on past `from`: the one line the host sends at once,
/// and then the lines after it. This machine has no terminal to read, so the
/// second is what says it is moving.
async fn runs_on(world: &World, from: i64) {
    world.printer.at_byte(from + 100);
    tokio::time::sleep(POLL * 3).await;
    world.printer.at_byte(from + 600);
}

/// The agent pauses the print from inside a turn of its own, as itself.
async fn the_agent_pauses(world: &World, print_id: PrintId) {
    world.agent.hold_turns();
    let held = world.agent.passes().len() + 1;
    let pass = world
        .agent
        .issued(held)
        .await
        .pop()
        .expect("the held turn's pass");
    let (status, answer) = sent(
        presenting(&pass.credential)
            .post(world.url(&format!("/prints/{print_id}/actions/pause")))
            .json(&json!({
                "reason": "the layers since the change are the wrong colour",
                "actor": agent(&session_of(print_id)),
            })),
    )
    .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    world.agent.release_turns();
}

/// Carrying on from a planned change well inside its reach is recorded at
/// once and checked once, the next scheduled check an interval after that
/// check; the agent's own pause is then given no scheduled check however long
/// it holds; and a person's resume at the machine is looked at at once, ahead
/// of the old schedule, the next scheduled check an interval after that look.
/// The machine is sent the agent's pause and nothing else.
#[tokio::test(flavor = "multi_thread")]
async fn a_print_carrying_on_is_looked_at_at_once_and_its_agents_pause_is_left_alone() {
    let (world, print_id) = printing_short_of_the_change().await;
    waits_at_the_change(&world, print_id).await;

    // The person confirms the change on the machine, and the host sends on.
    let turns_before = world.agent.turns().len();
    let carried_on = at_the_change() + 300;
    world.printer.at_byte(carried_on);
    let resumed = recorded(
        &world,
        print_id,
        "filament_change_planned_resumed",
        1,
        PROMPTLY,
    )
    .await;
    let resumed = resumed[0].clone();
    assert_eq!(
        resumed["payload"]["position"]["bytes"],
        json!(carried_on),
        "{resumed}"
    );
    let handed = turns(&world, turns_before + 1, PROMPTLY).await;
    assert_eq!(
        handed[turns_before].event.kind().as_str(),
        "filament_change_planned_resumed"
    );

    // The scheduled check after it is an interval after it, and the agent
    // pauses the print from inside that check.
    let observed_before = history_of(&world, print_id, "periodic_observation")
        .await
        .len();
    the_agent_pauses(&world, print_id).await;
    let observations = history_of(&world, print_id, "periodic_observation").await;
    assert_eq!(observations.len(), observed_before + 1, "{observations:#?}");
    let checked = observations[observed_before].clone();
    assert!(
        between(received(&resumed), received(&checked)) + SLACK >= INTERVAL,
        "the check after the change's came {:?} after it, inside the interval",
        between(received(&resumed), received(&checked))
    );

    // Three intervals of the agent's own pause give it no scheduled check.
    let paused_turns = world.agent.turns().len();
    tokio::time::sleep(INTERVAL * 3).await;
    let during = history_of(&world, print_id, "periodic_observation").await;
    assert_eq!(
        during.len(),
        observed_before + 1,
        "a scheduled check ran while the agent's pause held: {during:#?}"
    );
    assert_eq!(world.agent.turns().len(), paused_turns);

    // A person resumes it at the machine, outside this program.
    world
        .printer
        .runs_job(FILE, PrinterState::Printing, Some(1200));
    runs_on(&world, carried_on).await;
    let resumed_at = Timestamp::now();
    let handed = turns(&world, paused_turns + 1, PROMPTLY).await;
    let look = &handed[paused_turns].event;
    assert_eq!(look.kind().as_str(), "periodic_observation");
    assert!(
        between(resumed_at, look.received_at) < PROMPTLY,
        "the look came {:?} after the resume",
        between(resumed_at, look.received_at)
    );
    let looked = recorded(
        &world,
        print_id,
        "periodic_observation",
        observed_before + 2,
        PATIENCE,
    )
    .await;
    let next = recorded(
        &world,
        print_id,
        "periodic_observation",
        observed_before + 3,
        PATIENCE,
    )
    .await;
    let after_look = between(
        received(&looked[observed_before + 1]),
        received(&next[observed_before + 2]),
    );
    assert!(
        after_look + SLACK >= INTERVAL,
        "the check after the look came {after_look:?} after it, inside the interval"
    );
    // The next check is written down before its turn is handed, so wait for
    // that turn before asking whether the look was the only other one.
    let after_resume: Vec<String> = turns(&world, paused_turns + 2, PROMPTLY)
        .await
        .iter()
        .skip(paused_turns)
        .map(|turn| turn.event.kind().as_str().to_owned())
        .collect();
    assert_eq!(
        after_resume,
        vec!["periodic_observation", "periodic_observation"],
        "the resume was looked at more than once"
    );

    assert_eq!(world.printer.calls(), vec![Call::Pause]);
    world.server.stop().await;
}

/// The commands the machine is sent across a planned change carried on from,
/// the agent's pause and an operator's resume of it are exactly those two
/// actions: when the server looks, and when it hands the agent a turn, sends
/// the machine nothing.
///
/// This journey asks nothing of when the server looks, so it runs the same
/// before and after that changed: the change is carried on from past its reach
/// and the pause is held only as long as the agent's turn.
#[tokio::test(flavor = "multi_thread")]
async fn looking_as_a_print_carries_on_sends_the_machine_nothing() {
    let (world, print_id) = printing_short_of_the_change().await;
    waits_at_the_change(&world, print_id).await;
    world.printer.at_byte(at_the_change() + 4096 + 100);
    recorded(
        &world,
        print_id,
        "filament_change_planned_resumed",
        1,
        PATIENCE,
    )
    .await;

    the_agent_pauses(&world, print_id).await;
    let (status, answer) = world
        .post(
            &world.url(&format!("/prints/{print_id}/actions/resume")),
            &json!({
                "reason": "the right colour is loaded",
                "actor": "operator",
            }),
        )
        .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    runs_on(&world, at_the_change() + 4096 + 100).await;
    let handed = world.agent.turns().len();
    turns(&world, handed + 1, PATIENCE).await;

    assert_eq!(world.printer.calls(), vec![Call::Pause, Call::Resume]);
    world.server.stop().await;
}
