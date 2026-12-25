//! Every resume of a print, however it was made, and every pause made outside
//! printobserver, through the real server and the real `OctoPrint` adapter.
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

use crate::printer_stop_fixture::{
    HOST_PAUSE, HOST_PAUSED, HOST_RESUME, NOZZLE_C, RECORDED_CONTINUE, RECORDED_STALL,
    SENT_OWN_PAUSE, SENT_OWN_RESUME,
};
use crate::printer_stopping::{Bench, approved, decided, stall_position};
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
/// Counting reads of the job is no wait for that. A scheduled check and a
/// turn's context read the job too, and a few of theirs can come and go before
/// the watch's own next read; and the watch itself reads a printing job more
/// than once a round, so two reads can be the end of one round and the start of
/// the next, before that next one has noted what it read.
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

/// Longer than a pause made outside printobserver stands before it is recorded,
/// in seconds.
const NAMED_S: i64 = 11;

/// Let any pause standing now be recorded, with a few more reads for a second.
async fn a_pause_would_be_recorded(bench: &Bench) {
    bench.polled(2).await;
    bench.clock.to_seconds(bench.clock.stepped_s() + NAMED_S);
    bench.polled(4).await;
}

/// The print's one `print_paused`, for a pause standing now that is not
/// recorded yet: the clock is stepped only once the watch has found the pause,
/// because how long it has stood is counted from then.
async fn the_one_standing_pause(bench: &Bench) -> Value {
    the_watch_found_it_paused(bench).await;
    bench.clock.to_seconds(bench.clock.stepped_s() + NAMED_S);
    the_one_pause(bench).await
}

/// The print's one `print_paused`, once it is recorded and a second would have
/// been recorded too.
async fn the_one_pause(bench: &Bench) -> Value {
    bench.until("print_paused", 1).await;
    a_pause_would_be_recorded(bench).await;
    let paused = bench.events("print_paused").await;
    assert_eq!(paused.len(), 1, "{paused:#?}");
    paused[0].clone()
}

/// Assert the print's history holds no `print_paused`, once one would have been
/// recorded.
async fn no_pause_is_recorded(bench: &Bench, over: &str) {
    a_pause_would_be_recorded(bench).await;
    let paused = bench.events("print_paused").await;
    assert_eq!(paused, Vec::<Value>::new(), "{over}");
}

/// The printer saying it is printing again is the answer to its own resume, and
/// neither a second resume nor one made at the printer: resumed through
/// printobserver or in `OctoPrint`, the print has one `print_resumed` by that
/// route, whether the printer answers before the watch reads the job printing
/// or long after. Said with no resume sent to it, it is one resume, made at the
/// printer.
#[tokio::test(flavor = "multi_thread")]
async fn the_printers_own_answer_to_a_resume_is_no_second_resume() {
    for (route, answers_first) in [
        ("printobserver", false),
        ("printobserver", true),
        ("octoprint", false),
        ("octoprint", true),
        ("printer", true),
    ] {
        let bench = Bench::printing(UNREACHED).await;
        bench.octoprint.pause_scripts(&["M601"], &["M602"]);
        the_operator_pauses(&bench).await;
        bench.octoprint.pushes_logs(&[HOST_PAUSE, HOST_PAUSED]);
        bench.state("Paused");
        the_watch_found_it_paused(&bench).await;
        match route {
            "printobserver" => {
                let answer = bench.operator("resume", approved()).await;
                assert_eq!(decided(&answer), "accepted", "{answer}");
            }
            "octoprint" => bench.octoprint.pushes_logs(&[SENT_OWN_RESUME]),
            _ => {
                // Pressed at the printer: it says so, and OctoPrint follows,
                // its own script and all.
                bench.octoprint.pushes_logs(&[HOST_RESUME]);
                bench.octoprint.pushes_logs(&[SENT_OWN_RESUME]);
            }
        }
        if answers_first {
            if route != "printer" {
                bench.octoprint.pushes_logs(&[HOST_RESUME]);
            }
            bench.polled(3).await;
        }
        let at = bench.position();
        bench.state("Printing");
        bench.polled(2).await;
        bench.at(at + 11);
        bench.until("print_resumed", 1).await;
        if !answers_first {
            bench.clock.to_seconds(bench.clock.stepped_s() + 120);
            bench.polled(2).await;
            bench.octoprint.pushes_logs(&[HOST_RESUME]);
        }
        bench.at(at + MOVE_BYTES);
        bench.until("resume_restored", 1).await;

        let resumed = the_one_resume(&bench).await;
        let payload = &resumed["payload"];
        assert_eq!(payload["route"], json!(route), "{answers_first}: {resumed}");
        assert_eq!(payload["resumed_by"], json!("operator"), "{resumed}");
        assert_eq!(bench.events("resume_restored").await.len(), 1);
        no_pause_is_recorded(&bench, route).await;
    }
}

/// A pause made in `OctoPrint` is one `print_paused`, by `OctoPrint` and
/// recorded before the resume that ends it — one resumed at once, before the
/// pause had stood long, included. Its message claims no other route.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_made_in_octoprint_is_recorded_once() {
    for resumed_at_once in [false, true] {
        let bench = Bench::printing(UNREACHED).await;
        bench.octoprint.pushes_logs(&[SENT_OWN_PAUSE]);
        bench.state("Pausing");
        bench.polled(2).await;
        bench.octoprint.pushes_logs(&[HOST_PAUSE, HOST_PAUSED]);
        bench.state("Paused");
        bench.polled(3).await;
        if !resumed_at_once {
            the_one_standing_pause(&bench).await;
        }
        bench.octoprint.pushes_logs(&[SENT_OWN_RESUME]);
        resumed_in_octoprint(&bench).await;
        let resumed = the_one_resume(&bench).await;
        assert_eq!(resumed["payload"]["route"], json!("octoprint"));

        let paused = the_one_pause(&bench).await;
        let payload = &paused["payload"];
        assert_eq!(payload["paused_by"], json!("operator"), "{paused}");
        assert_eq!(payload["route"], json!("octoprint"), "{paused}");
        let message = message_of(&paused);
        assert!(message.contains("in OctoPrint"), "{message}");
        claims_none_of(&message, &["at the printer", "at its screen"]);
        assert!(
            paused["received_at"].as_str() <= resumed["received_at"].as_str(),
            "{paused} after {resumed}"
        );
        assert_eq!(bench.stop_counts().await, [0, 0, 0]);
    }
}

/// A pause made at the printer is one `print_paused` by the route `printer`,
/// beside the `printer_stop_reached` the printer's request opens. The printer
/// sends the same line for a pause it makes itself, so the message says the
/// printer paused and claims nobody pressed anything.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_made_at_the_printer_is_recorded_once() {
    let bench = Bench::printing(UNREACHED).await;
    bench.octoprint.pushes_logs(&[HOST_PAUSE]);
    bench.until("print_paused", 1).await;
    bench.state("Pausing");
    bench.polled(2).await;
    // OctoPrint follows it, its own script and all, and the printer says it
    // paused.
    bench.octoprint.pushes_logs(&[SENT_OWN_PAUSE, HOST_PAUSED]);
    bench.state("Paused");
    let paused = the_one_pause(&bench).await;
    let payload = &paused["payload"];
    assert_eq!(payload["paused_by"], json!("operator"), "{paused}");
    assert_eq!(payload["route"], json!("printer"), "{paused}");
    let message = message_of(&paused);
    assert!(
        message.starts_with("The printer paused the print"),
        "{message}"
    );
    assert!(message.contains("whether somebody"), "{message}");
    claims_none_of(&message, &["in OctoPrint"]);
    let stops = bench.events("printer_stop_reached").await;
    assert_eq!(stops.len(), 1, "{stops:#?}");
    assert_eq!(stops[0]["payload"]["cause"], json!("printer_request"));
}

/// With the terminal unreadable nothing shows where a pause was made, and its
/// record says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_with_no_terminal_claims_no_route() {
    let bench = Bench::printing(UNREACHED).await;
    bench.octoprint.refuses_sockets(true);
    bench.octoprint.drops_sockets();
    bench.polled(3).await;
    bench.state("Paused");
    let paused = the_one_standing_pause(&bench).await;
    assert_eq!(paused["payload"]["route"], json!("unknown"), "{paused}");
    claims_none_of(&message_of(&paused), &["in OctoPrint", "at the printer"]);
}

/// The failure detector's own pause is one printobserver did not make, so it is
/// one `print_paused`, whose message names the detector — as soon as its alert
/// arrives, however long the alert's picture takes to fetch.
#[tokio::test(flavor = "multi_thread")]
async fn the_detectors_pause_is_recorded_naming_it() {
    let bench = Bench::printing(UNREACHED).await;
    bench.state("Paused");
    bench.polled(2).await;
    // A host that takes the connection and never answers it.
    let unanswering = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    let at = unanswering.local_addr().expect("the address it bound");
    let mut alert = failure_alert(4211, &format!("http://{at}/frame.jpg"));
    alert["event"]["print_paused"] = json!(true);
    alert["print"]["filename"] = json!(crate::printer_stop_fixture::FILE);
    alert["print"]["started_at"] = json!(bench.job_started());
    bench.post(&alert).await;
    bench.until("obico_failure_alert", 1).await;
    let paused = the_one_pause(&bench).await;
    assert_eq!(paused["payload"]["paused_by"], json!("operator"));
    assert!(
        message_of(&paused).starts_with("The failure detector paused the print"),
        "{paused}"
    );
}

/// A pause through printobserver, by the operator or the agent, a planned
/// filament change and a stop the printer made itself — a stall, or its asking
/// for filament — are recorded as what they are, and add no `print_paused`,
/// while each stands or after it is carried on from. Nor does a server started
/// again over a pause printobserver sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_recorded_as_something_else_adds_no_pause() {
    for by in ["operator", "agent"] {
        let mut bench = Bench::printing(UNREACHED).await;
        bench.octoprint.pause_scripts(&["M601"], &["M602"]);
        if by == "operator" {
            the_operator_pauses(&bench).await;
            bench.state("Pausing");
            bench.polled(2).await;
            bench.state("Paused");
        } else {
            the_agent_pauses(&bench).await;
        }
        bench.octoprint.pushes_logs(&[HOST_PAUSE, HOST_PAUSED]);
        no_pause_is_recorded(&bench, by).await;
        bench.restart().await;
        no_pause_is_recorded(&bench, "after a restart").await;
        resumed_in_octoprint(&bench).await;
        no_pause_is_recorded(&bench, "after its resume").await;
    }

    let bench = Bench::printing(UNREACHED).await;
    bench.reports("Pausing", bench.gcode.change_at);
    bench.polled(3).await;
    bench.reports("Paused", bench.gcode.change_at);
    bench.octoprint.pushes_logs(&[HOST_PAUSE, HOST_PAUSED]);
    bench.polled(3).await;
    bench.filament_change().await;
    bench.until("filament_change_planned_reached", 1).await;
    no_pause_is_recorded(&bench, "a planned change").await;
    bench.reports("Printing", bench.gcode.change_at + 5_000);
    bench.until("filament_change_planned_resumed", 1).await;
    no_pause_is_recorded(&bench, "after a planned change").await;
    assert_eq!(bench.events("print_resumed").await, Vec::<Value>::new());

    let bench = Bench::printing(UNREACHED).await;
    bench.octoprint.pushes_logs(&RECORDED_STALL);
    bench.until("printer_stop_reached", 1).await;
    no_pause_is_recorded(&bench, "a stall").await;

    let bench = Bench::printing(UNREACHED).await;
    bench.state("Paused");
    bench.polled(2).await;
    bench.filament_change().await;
    let reached = bench.until("printer_stop_reached", 1).await;
    assert_eq!(reached[0]["payload"]["cause"], json!("filament_request"));
    no_pause_is_recorded(&bench, "a filament request").await;
}

/// A pause the store failed to write down is written by a later read, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_the_store_refused_is_written_by_a_later_read() {
    let bench = Bench::printing(UNREACHED).await;
    bench.held.refusing_kind("print_paused", true);
    bench.state("Paused");
    the_watch_found_it_paused(&bench).await;
    no_pause_is_recorded(&bench, "while the store refuses it").await;
    bench.held.refusing_kind("print_paused", false);
    bench.until("print_paused", 1).await;
    the_one_pause(&bench).await;
}

/// A pause the print ends in is recorded before the print closes, however soon
/// it ends; a store that refuses the pause leaves the print open, to the watch
/// and to an operator's own close, until it takes both.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_the_print_ends_in_is_recorded_before_it_closes() {
    let bench = Bench::printing(UNREACHED).await;
    bench.held.refusing_kind("print_paused", true);
    bench.state("Paused");
    bench.polled(2).await;
    bench.state("Operational");
    bench.polled(4).await;
    bench
        .operator("close_print", json!({ "outcome": "cancelled" }))
        .await;
    assert!(bench.events("print_ended").await.is_empty());

    bench.held.refusing_kind("print_paused", false);
    bench.until("print_ended", 1).await;
    let paused = the_one_pause(&bench).await;
    let ended = bench.events("print_ended").await;
    assert_eq!(ended.len(), 1, "{ended:#?}");
    assert!(
        paused["received_at"].as_str() <= ended[0]["received_at"].as_str(),
        "{paused} after {ended:#?}"
    );
}
