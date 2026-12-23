//! Every resume of a print, however it was made, through the real server and
//! the real `OctoPrint` adapter.
//!
//! The printer is the scripted `OctoPrint` of [`Bench`]: a real HTTP server
//! and a real push socket on a loopback socket, printing the generated file of
//! `support/printer_stop_fixture.rs`. A resume made in `OctoPrint` is the job
//! going through `Resuming` back to `Printing` with nothing sent from here; one
//! made at the printer's screen after a stall is the recorded lines of a real
//! stall and of the person's Continue after it, pushed in order, and the job
//! moving on. Time is the bench's stepped clock, so three minutes take none.
//!
//! What is asserted is what a client observes: the print's history read
//! through the API, the answer to each action, what the scripted `OctoPrint`
//! was sent, and the turns — with the facts each was handed — the agent was
//! given.

use std::time::Duration;

use printobserver_supervisor_api::TurnRequest;
use printobserver_types::serde_json::{Value, json};

use crate::printer_stop_fixture::{NOZZLE_C, RECORDED_CONTINUE, RECORDED_STALL};
use crate::printer_stopping::{Bench, decided, stall_position};
use crate::stalling_firmware::MOVE_BYTES;
use crate::world::{failure_alert, presenting, set};

/// A scheduled-check interval no journey reaches unless it says so.
const UNREACHED: Duration = Duration::from_secs(24 * 60 * 60);

/// A scheduled-check interval a journey waits several of in real time.
const INTERVAL: Duration = Duration::from_secs(1);

/// How long a journey waits for what the server should do on its own.
const PATIENCE: Duration = Duration::from_secs(20);

/// The reason the agent gives for its pause.
const AGENT_REASON: &str = "the agent asked for it";

/// The reason the operator gives for every action.
const OPERATOR_REASON: &str = "the operator asked for it";

/// What the nozzle reads from the agent's pause on, a few degrees under the
/// target it printed at.
const COOLED_C: f64 = NOZZLE_C - 5.0;

/// How long after a resume a print still unmoved is left alone, in seconds.
const SETTLE_S: i64 = 180;

/// The print's one `print_resumed`, once it is recorded and a few more reads
/// have added no second.
async fn the_one_resume(bench: &Bench) -> Value {
    bench.until("print_resumed", 1).await;
    bench.polled(4).await;
    let resumed = bench.events("print_resumed").await;
    assert_eq!(resumed.len(), 1, "{resumed:#?}");
    resumed[0].clone()
}

/// The `action_requested` event of the print's latest pause.
async fn the_pause_request(bench: &Bench) -> Value {
    bench
        .events("action_requested")
        .await
        .into_iter()
        .rfind(|event| event["payload"]["action"]["action"] == json!("pause"))
        .expect("a pause was requested")
}

/// Wait until the watch has found the print's pause taken: the check before
/// a resume says how long it has stood still only from then.
///
/// Counting reads of the job is no wait for that, because a scheduled check
/// and a turn's context read the job too, and a few of theirs can come and go
/// before the watch's own next read.
async fn the_watch_found_it_paused(bench: &Bench) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let check = bench
            .get(&format!("/prints/{}/check_resume", bench.print_id))
            .await;
        if check["paused_s"].is_i64() {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the watch never found the pause taken: {check}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The agent pauses the print from inside the turn an alert gave it, and
/// `OctoPrint` then reports it paused.
async fn the_agent_pauses(bench: &Bench) -> Value {
    let paused = bench.as_agent("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");
    bench.state("Paused");
    the_watch_found_it_paused(bench).await;
    the_pause_request(bench).await
}

/// The operator pauses the print through printobserver.
async fn the_operator_pauses(bench: &Bench) -> Value {
    let paused = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");
    the_pause_request(bench).await
}

/// A person resumes the print in `OctoPrint`'s own page, at the position it
/// stands at: `OctoPrint` reports it resuming, then printing.
async fn resumed_in_octoprint(bench: &Bench) {
    bench.state("Resuming");
    bench.polled(2).await;
    bench.state("Printing");
    bench.polled(2).await;
}

/// The message of one resume, which says what its record says and claims no
/// route it does not.
fn message_of(resumed: &Value) -> String {
    resumed["payload"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("a resume carries a message: {resumed}"))
        .to_owned()
}

/// Assert a message claims none of these routes.
fn claims_none_of(message: &str, routes: &[&str]) {
    for route in routes {
        assert!(!message.contains(route), "{message} claims {route}");
    }
}

/// The turns the agent has been handed whose event is a look or a scheduled
/// check.
fn looks(bench: &Bench) -> Vec<TurnRequest> {
    bench
        .agent
        .turns()
        .into_iter()
        .filter(|turn| turn.event.kind().as_str() == "periodic_observation")
        .collect()
}

/// Wait until the agent has been handed `count` looks.
async fn looked(bench: &Bench, count: usize) -> Vec<TurnRequest> {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let found = looks(bench);
        if found.len() >= count {
            return found;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the agent was handed {} looks, not {count}",
            found.len()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The last resume one turn was handed in its facts.
fn last_resume_of(turn: &TurnRequest) -> Value {
    turn.facts
        .as_ref()
        .and_then(|facts| facts.get("last_resume"))
        .cloned()
        .unwrap_or_else(|| panic!("the turn was handed no last resume: {:?}", turn.facts))
}

/// A configuration granting the agent and the supervisor a resume.
fn granting_resumes(configured: &mut toml::Value) {
    let granted = |actions: &[&str]| {
        toml::Value::Array(
            actions
                .iter()
                .map(|action| toml::Value::String((*action).to_owned()))
                .collect(),
        )
    };
    set(
        configured,
        "safety.actions.agent",
        granted(&["pause", "resume", "set_feedrate_factor", "set_fan_percent"]),
    );
    set(
        configured,
        "safety.actions.system",
        granted(&["resume", "set_feedrate_factor", "set_fan_percent"]),
    );
}

/// A resume made directly in `OctoPrint`, over the agent's pause, is one
/// `print_resumed`: the operator's, by the route `octoprint` a read of
/// `OctoPrint` resuming showed, over the agent's reason and pause, with a
/// message saying the same and claiming no more.
#[tokio::test(flavor = "multi_thread")]
async fn a_resume_made_in_octoprint_is_the_operators_over_the_agents_pause() {
    let bench = Bench::printing(UNREACHED).await;
    let pause = the_agent_pauses(&bench).await;
    resumed_in_octoprint(&bench).await;

    let resumed = the_one_resume(&bench).await;
    let payload = &resumed["payload"];
    assert_eq!(payload["resumed_by"], json!("operator"), "{resumed}");
    assert_eq!(payload["route"], json!("octoprint"), "{resumed}");
    assert_eq!(
        payload["resumed_over"],
        json!({ "reason": AGENT_REASON, "event_id": pause["id"] }),
        "{resumed}"
    );
    let message = message_of(&resumed);
    assert!(message.contains("in OctoPrint"), "{message}");
    assert!(message.contains("the agent's pause"), "{message}");
    assert!(message.contains(AGENT_REASON), "{message}");
    claims_none_of(&message, &["at the printer", "through printobserver"]);
    assert_eq!(bench.pauses_and_resumes(), vec!["pause".to_owned()]);
}

/// The recorded lines of a real stall, then of the person's Continue after
/// it, pushed in order with the job printing on: one printer stop, and one
/// `print_resumed` for that Continue — the operator's, at the printer, over
/// the stop and its cause.
#[tokio::test(flavor = "multi_thread")]
async fn the_recorded_continue_after_a_stall_is_one_resume_at_the_printer() {
    let bench = Bench::printing(UNREACHED).await;
    let at = stall_position(&bench);
    bench.at(at);
    bench.polled(2).await;
    bench.octoprint.pushes_logs(&RECORDED_STALL);
    let reached = bench.until("printer_stop_reached", 1).await.remove(0);
    bench.polled(3).await;
    assert!(bench.events("print_resumed").await.is_empty());

    bench.octoprint.pushes_logs(&RECORDED_CONTINUE);
    bench.polled(3).await;
    bench.at(at + MOVE_BYTES);
    bench.polled(2).await;
    bench.at(at + 2 * MOVE_BYTES);
    bench.until("printer_stop_ended", 1).await;

    let resumed = the_one_resume(&bench).await;
    let payload = &resumed["payload"];
    assert_eq!(payload["resumed_by"], json!("operator"), "{resumed}");
    assert_eq!(payload["route"], json!("printer"), "{resumed}");
    assert_eq!(
        payload["resumed_over"]["event_id"], reached["id"],
        "{resumed}"
    );
    let reason = payload["resumed_over"]["reason"]
        .as_str()
        .unwrap_or_default();
    assert!(reason.contains("its extruder motor stalled"), "{resumed}");
    let message = message_of(&resumed);
    assert!(message.contains("at the printer"), "{message}");
    assert!(message.contains("the printer's own stop"), "{message}");
    claims_none_of(&message, &["in OctoPrint", "through printobserver"]);
    assert_eq!(bench.events("printer_stop_reached").await.len(), 1);
    assert!(bench.pauses_and_resumes().is_empty(), "something was sent");
}

/// An operator's resume through printobserver of the agent's pause is one
/// `print_resumed`, by the route `printobserver`, over the agent's pause; the
/// reads that find the job paused and then printing after it add none.
#[tokio::test(flavor = "multi_thread")]
async fn an_operators_resume_here_is_one_resume_through_printobserver() {
    let bench = Bench::printing(UNREACHED).await;
    let pause = the_agent_pauses(&bench).await;
    let answer = bench.operator("resume", json!({})).await;
    assert_eq!(decided(&answer), "accepted", "{answer}");
    bench.polled(2).await;
    resumed_in_octoprint(&bench).await;

    let resumed = the_one_resume(&bench).await;
    let payload = &resumed["payload"];
    assert_eq!(payload["resumed_by"], json!("operator"), "{resumed}");
    assert_eq!(payload["route"], json!("printobserver"), "{resumed}");
    assert_eq!(
        payload["resumed_over"],
        json!({ "reason": AGENT_REASON, "event_id": pause["id"] }),
        "{resumed}"
    );
    let message = message_of(&resumed);
    assert!(
        message.starts_with("The operator resumed the print through printobserver"),
        "{message}"
    );
    claims_none_of(&message, &["in OctoPrint", "at the printer"]);
    assert_eq!(
        bench.pauses_and_resumes(),
        vec!["pause".to_owned(), "resume".to_owned()]
    );
}

/// A pause `OctoPrint` never finished, the job going from `Pausing` back to
/// `Printing` with nothing sent from here, is one `print_resumed`: the
/// operator's, by no route anything showed, over the operator's pause.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_that_never_finished_is_one_resume() {
    let bench = Bench::printing(UNREACHED).await;
    let pause = the_operator_pauses(&bench).await;
    bench.state("Pausing");
    bench.polled(3).await;
    bench.state("Printing");

    let resumed = the_one_resume(&bench).await;
    let payload = &resumed["payload"];
    assert_eq!(payload["resumed_by"], json!("operator"), "{resumed}");
    assert_eq!(payload["route"], json!("unknown"), "{resumed}");
    assert_eq!(
        payload["resumed_over"],
        json!({ "reason": OPERATOR_REASON, "event_id": pause["id"] }),
        "{resumed}"
    );
    let message = message_of(&resumed);
    assert!(
        message.contains("before its pause had finished"),
        "{message}"
    );
    assert!(message.contains(OPERATOR_REASON), "{message}");
    claims_none_of(
        &message,
        &["in OctoPrint", "at the printer", "through printobserver"],
    );
    assert_eq!(bench.pauses_and_resumes(), vec!["pause".to_owned()]);
}

/// A planned colour change carried on from keeps its own
/// `filament_change_planned_resumed`, and gives no `print_resumed`.
#[tokio::test(flavor = "multi_thread")]
async fn a_planned_colour_change_gives_no_resume() {
    let bench = Bench::printing(UNREACHED).await;
    bench.at(bench.gcode.change_at - 200);
    bench.polled(2).await;
    bench.reports("Paused", bench.gcode.change_at);
    bench.polled(3).await;
    bench.filament_change().await;
    bench.until("filament_change_planned_reached", 1).await;
    bench.reports("Printing", bench.gcode.change_at + 5_000);
    bench.until("filament_change_planned_resumed", 1).await;
    bench.polled(4).await;
    assert_eq!(bench.events("print_resumed").await, Vec::<Value>::new());
}

/// The detector paused the print and the agent adjusted it: printobserver's
/// own resume is one `print_resumed`, the system's, by the route
/// `printobserver`, over the detector's pause and its alert.
#[tokio::test(flavor = "multi_thread")]
async fn the_resume_an_adjustment_earns_is_the_systems_over_the_detectors_pause() {
    let bench = Bench::printing_with(UNREACHED, granting_resumes).await;
    bench.state("Paused");
    bench.polled(2).await;

    bench.agent.hold_turns();
    let issued = bench.agent.passes().len();
    let mut alert = failure_alert(4211, "http://127.0.0.1:1/frame.jpg");
    alert["event"]["print_paused"] = json!(true);
    alert["print"]["filename"] = json!(crate::printer_stop_fixture::FILE);
    alert["print"]["started_at"] = json!(bench.job_started());
    bench.post(&alert).await;
    let pass = bench
        .agent
        .issued(issued + 1)
        .await
        .pop()
        .expect("the alert's turn was issued a pass");
    let adjusted = bench
        .ask(
            &presenting(&pass.credential),
            "set_feedrate_factor",
            &json!({
                "reason": "slower over the overhang",
                "actor": { "agent": { "session_name": pass.session_name } },
                "factor": 0.9,
                "duration_s": 600,
            }),
        )
        .await;
    assert_eq!(decided(&adjusted), "accepted", "{adjusted}");
    bench.agent.release_turns();

    let resumed = the_one_resume(&bench).await;
    let payload = &resumed["payload"];
    assert_eq!(payload["resumed_by"], json!("system"), "{resumed}");
    assert_eq!(payload["route"], json!("printobserver"), "{resumed}");
    let alert_event = bench
        .events("obico_failure_alert")
        .await
        .pop()
        .expect("the alert was recorded");
    assert_eq!(
        payload["resumed_over"]["event_id"], alert_event["id"],
        "{resumed}"
    );
    assert_eq!(
        payload["resumed_over"]["reason"],
        json!("the failure detector paused the print on a failure alert"),
        "{resumed}"
    );
    let message = message_of(&resumed);
    assert!(
        message.starts_with("printobserver resumed the print itself"),
        "{message}"
    );
    assert!(
        message.contains("the failure detector's pause"),
        "{message}"
    );
    assert_eq!(bench.pauses_and_resumes(), vec!["resume".to_owned()]);
}

/// The agent paused the print and resumes it through printobserver: one
/// `print_resumed`, the agent's, by the route `printobserver`, over its own
/// pause.
#[tokio::test(flavor = "multi_thread")]
async fn the_agents_resume_of_its_own_pause_is_the_agents() {
    let bench = Bench::printing_with(UNREACHED, granting_resumes).await;
    let pause = the_agent_pauses(&bench).await;
    let answer = bench.as_agent("resume", json!({})).await;
    assert_eq!(decided(&answer), "accepted", "{answer}");
    resumed_in_octoprint(&bench).await;

    let resumed = the_one_resume(&bench).await;
    let payload = &resumed["payload"];
    assert_eq!(payload["resumed_by"], json!("agent"), "{resumed}");
    assert_eq!(payload["route"], json!("printobserver"), "{resumed}");
    assert_eq!(
        payload["resumed_over"],
        json!({ "reason": AGENT_REASON, "event_id": pause["id"] }),
        "{resumed}"
    );
    assert!(
        message_of(&resumed).starts_with("The supervising agent resumed the print"),
        "{resumed}"
    );
}

/// Whether an event is a check that read the nozzle at `actual_c`.
fn reads_nozzle_at(event: &Value, actual_c: f64) -> bool {
    event["kind"] == json!("periodic_observation")
        && event["payload"]["printer"]["tools"][0]["actual_c"]["value"].as_f64() == Some(actual_c)
}

/// The checks written down that read the nozzle at `actual_c`.
async fn checks_reading(bench: &Bench, actual_c: f64) -> usize {
    bench
        .events("periodic_observation")
        .await
        .iter()
        .filter(|check| reads_nozzle_at(check, actual_c))
        .count()
}

/// The looks the agent was handed whose check read the nozzle at `actual_c`.
fn looks_reading(bench: &Bench, actual_c: f64) -> Vec<TurnRequest> {
    looks(bench)
        .into_iter()
        .filter(|turn| {
            let event = printobserver_types::serde_json::to_value(&turn.event)
                .expect("a turn's event is JSON");
            reads_nozzle_at(&event, actual_c)
        })
        .collect()
}

/// After a person's resume in `OctoPrint` with the file position unchanged,
/// neither the look nor any scheduled check starts, however many intervals
/// pass; the look starts the moment the position moves, and the facts it is
/// handed say who resumed, how long ago, over what, and that it has moved.
///
/// A check the server started as the agent's pause was sent reads the print
/// still printing and may be written down, and handed to the agent, after
/// the pause is taken; the nozzle reads a few degrees cooler only once the
/// printer reports the pause taken and the watch has read it so, so only the
/// checks and looks that read the printer after it count. Cooled any earlier,
/// a check reading the job still printing reads the cooled nozzle too, and
/// on a slow runner its frame and its write land after the count below.
#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_print_is_looked_at_once_it_moves() {
    let bench = Bench::printing(INTERVAL).await;
    let pause = the_agent_pauses(&bench).await;
    bench.octoprint.tools_read(COOLED_C);
    resumed_in_octoprint(&bench).await;
    bench.until("print_resumed", 1).await;

    tokio::time::sleep(INTERVAL * 4).await;
    bench.polled(3).await;
    assert_eq!(
        checks_reading(&bench, COOLED_C).await,
        0,
        "a look or a check started after the pause, before the print moved"
    );
    assert!(looks_reading(&bench, COOLED_C).is_empty());

    bench.at(bench.position() + MOVE_BYTES);
    let deadline = tokio::time::Instant::now() + PATIENCE;
    let turn = loop {
        if let Some(turn) = looks_reading(&bench, COOLED_C).into_iter().next() {
            break turn;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the agent was handed no look once the print moved"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let last = last_resume_of(&turn);
    assert_eq!(last["resumed_by"], json!("operator"), "{last}");
    assert_eq!(last["file_position_advanced"], json!(true), "{last}");
    assert_eq!(
        last["resumed_over"],
        json!({ "reason": AGENT_REASON, "event_id": pause["id"] }),
        "{last}"
    );
    assert!(last["ago_s"].as_i64().is_some_and(|ago| ago >= 0), "{last}");
}

/// While the resume a read found is still being written down, the print is
/// given no look and no scheduled check: until the record is written, nothing
/// else says the print was resumed and has not moved since.
#[tokio::test(flavor = "multi_thread")]
async fn a_resume_being_written_down_holds_every_check() {
    let bench = Bench::printing(INTERVAL).await;
    the_agent_pauses(&bench).await;
    bench.octoprint.tools_read(COOLED_C);
    bench.held.hold_the_next("print_resumed");
    bench.state("Printing");
    tokio::time::timeout(PATIENCE, bench.held.holding())
        .await
        .expect("the watch began writing the resume down");

    tokio::time::sleep(INTERVAL * 4).await;
    bench.polled(3).await;
    let checked = checks_reading(&bench, COOLED_C).await;
    let looked_at = looks_reading(&bench, COOLED_C).len();
    // Written before anything is asserted, so a check found here fails the
    // journey rather than leaving the watch inside the write.
    bench.held.let_through();
    assert_eq!(
        (checked, looked_at),
        (0, 0),
        "a check was taken of the cooled print while its resume was being written down"
    );
    bench.until("print_resumed", 1).await;
    tokio::time::sleep(INTERVAL * 2).await;
    bench.polled(3).await;
    assert_eq!(checks_reading(&bench, COOLED_C).await, 0);
    bench.at(bench.position() + MOVE_BYTES);
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while looks_reading(&bench, COOLED_C).is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the agent was handed no look once the print moved"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The pause the print's latest resume was over, as its context states it.
async fn last_resumed_over(bench: &Bench) -> Value {
    let context = bench
        .get(&format!("/prints/{}/context", bench.print_id))
        .await;
    context["context"]["last_resume"]["resumed_over"]["event_id"].clone()
}

/// A resume the store refused to write down is not the print's latest: its
/// context names the resume before it again, and the pause it would have
/// ended still holds the print. The next resume is then written once, over
/// that same pause.
///
/// The printer pauses again while the write is still in flight, so nothing
/// resumes the print between the refusal and what is read after it.
#[tokio::test(flavor = "multi_thread")]
async fn a_resume_the_store_refused_leaves_the_one_before_it_and_its_pause() {
    let bench = Bench::printing(UNREACHED).await;
    let first = the_agent_pauses(&bench).await;
    resumed_in_octoprint(&bench).await;
    bench.until("print_resumed", 1).await;
    assert_eq!(last_resumed_over(&bench).await, first["id"]);

    let second = the_agent_pauses(&bench).await;
    assert_ne!(second["id"], first["id"]);
    bench.held.hold_the_next("print_resumed");
    bench.state("Printing");
    tokio::time::timeout(PATIENCE, bench.held.holding())
        .await
        .expect("the watch began writing the resume down");
    bench.state("Paused");
    bench.held.refusing_kind("print_resumed", true);
    bench.held.let_through();
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let over = last_resumed_over(&bench).await;
        if over == first["id"] {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the resume never written down is still the print's latest, over {over}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(bench.events("print_resumed").await.len(), 1);

    bench.held.refusing_kind("print_resumed", false);
    bench.state("Printing");
    bench.until("print_resumed", 2).await;
    bench.polled(4).await;
    let resumed = bench.events("print_resumed").await;
    assert_eq!(resumed.len(), 2, "{resumed:#?}");
    assert_eq!(
        resumed[1]["payload"]["resumed_over"],
        json!({ "reason": AGENT_REASON, "event_id": second["id"] }),
        "{resumed:#?}"
    );
    assert_eq!(last_resumed_over(&bench).await, second["id"]);
}

/// A printer finishing its move as the agent's pause is sent goes on
/// printing for a while, and a scheduled check may read it so; once it reports
/// the pause taken, that check has ended nothing, and the agent's pause holds
/// every scheduled check until the print is resumed.
#[tokio::test(flavor = "multi_thread")]
async fn the_agents_pause_still_holds_after_a_check_ran_while_it_was_being_taken() {
    let bench = Bench::printing(INTERVAL).await;
    let before = bench.events("periodic_observation").await.len();
    let paused = bench.as_agent("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");
    bench.until("periodic_observation", before + 1).await;
    bench.state("Paused");
    bench.polled(3).await;
    let observed = bench.events("periodic_observation").await.len();

    tokio::time::sleep(INTERVAL * 4).await;
    bench.polled(3).await;
    assert_eq!(
        bench.events("periodic_observation").await.len(),
        observed,
        "a scheduled check started while the agent's pause held the print"
    );
}

/// A resumed print that never moves is left alone until 3 minutes have
/// passed, and is then looked at, the facts saying it has not moved since a
/// person resumed it 3 minutes ago over the agent's pause.
#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_print_that_never_moves_is_looked_at_after_three_minutes() {
    let bench = Bench::printing(UNREACHED).await;
    let pause = the_agent_pauses(&bench).await;
    let handed = looks(&bench).len();
    resumed_in_octoprint(&bench).await;
    bench.until("print_resumed", 1).await;
    let stepped = bench.clock.stepped_s();

    bench.clock.to_seconds(stepped + SETTLE_S - 10);
    bench.polled(4).await;
    assert_eq!(looks(&bench).len(), handed, "the print was looked at early");

    bench.clock.to_seconds(stepped + SETTLE_S);
    let turn = looked(&bench, handed + 1).await.remove(handed);
    let last = last_resume_of(&turn);
    assert_eq!(last["file_position_advanced"], json!(false), "{last}");
    assert_eq!(last["resumed_by"], json!("operator"), "{last}");
    assert_eq!(last["resumed_over"]["event_id"], pause["id"], "{last}");
    assert!(
        last["ago_s"].as_i64().is_some_and(|ago| ago >= SETTLE_S),
        "{last}"
    );
}

/// A failure alert 10 seconds after a person's resume, the print not yet
/// moved, starts its turn at once; the facts that turn is handed say who
/// resumed it, how long ago, over what and that it has not moved; and the
/// pause it asks for is accepted and sent.
#[tokio::test(flavor = "multi_thread")]
async fn an_alert_just_after_a_resume_is_answered_and_its_pause_sent() {
    let bench = Bench::printing(UNREACHED).await;
    let pause = the_agent_pauses(&bench).await;
    resumed_in_octoprint(&bench).await;
    bench.until("print_resumed", 1).await;
    let stepped = bench.clock.stepped_s();
    bench.clock.to_seconds(stepped + 10);
    bench.polled(2).await;

    let turns_before = bench.agent.turns().len();
    let paused = bench.as_agent("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");
    assert_eq!(
        bench.pauses_and_resumes(),
        vec!["pause".to_owned(), "pause".to_owned()]
    );
    let turns = bench.agent.turns();
    let turn = turns
        .get(turns_before)
        .unwrap_or_else(|| panic!("the alert was given no turn: {turns:#?}"));
    assert_eq!(turn.event.kind().as_str(), "obico_failure_alert");
    let last = last_resume_of(turn);
    assert_eq!(last["resumed_by"], json!("operator"), "{last}");
    assert_eq!(last["file_position_advanced"], json!(false), "{last}");
    assert_eq!(
        last["resumed_over"],
        json!({ "reason": AGENT_REASON, "event_id": pause["id"] }),
        "{last}"
    );
    assert!(
        last["ago_s"]
            .as_i64()
            .is_some_and(|ago| (10..SETTLE_S).contains(&ago)),
        "{last}"
    );
}
