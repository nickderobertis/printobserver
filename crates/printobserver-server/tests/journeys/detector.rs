//! Which `Obico` printer the failure detector is read of when none is named,
//! and the check a client asks before a print that its record is read.
//!
//! `Obico`'s REST API is the loopback host of `support/obico_api.rs`, holding
//! the recorded printer and whichever others a journey adds; every request it
//! receives is kept, so a journey says which reads reached it, in what order
//! and how many per observation interval. What is asserted beside that is
//! what the status and the check answer, and that the check asks the machine
//! nothing and opens no print.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use printobserver_server::{CHECK_DETECTOR, operation};
use printobserver_types::serde_json::{Value, json};

use crate::agent::{StandInAgent, session_of};
use crate::binding::{held_turn, sent};
use crate::minted::minted;
use crate::obico_api::{Host, Mood, Request};
use crate::printer::RecordingPrinter;
use crate::scoring::{
    INTERVAL_S, PATIENCE, keep_scoring, post, status_detector, until_status, watching,
};
use crate::world::{World, presenting, set};

/// The operations this file drives.
pub const DRIVEN_THERE: [&str; 1] = [CHECK_DETECTOR];

/// The printer the recorded answer is.
const RECORDED: i64 = crate::obico_api::RECORDED_PRINTER_ID;

/// The path `Obico` lists every printer of the token's user at.
const LIST_PATH: &str = "/api/v1/printers/";

/// The path one printer's record is read at.
fn record_path(id: i64) -> String {
    format!("/api/v1/printers/{id}/")
}

/// The paths of every request `host` received, in order.
fn paths(host: &Host) -> Vec<String> {
    host.received()
        .iter()
        .map(|request| request.path().to_owned())
        .collect()
}

/// Wait until `host` has received `count` requests in all.
async fn until_received(host: &Host, count: usize) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while host.received().len() < count {
        assert!(
            tokio::time::Instant::now() < deadline,
            "only {} requests reached the host: {:?}",
            host.received().len(),
            paths(host)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Post `body` to the ingress and wait until the server has handled it.
///
/// The ingress answers once a body is queued, inside `Obico`'s posting
/// timeout, and reads the printer it names afterwards; so what a journey
/// asserts of that printer waits on the handling itself.
async fn handled(world: &World, body: &Value) {
    let mut completions = world.server.completions();
    let before = *completions.borrow_and_update();
    post(world, body).await;
    tokio::time::timeout(PATIENCE, completions.wait_for(|done| *done > before))
        .await
        .expect("the server handles the body it took")
        .expect("the ingress worker is running");
}

/// The second printer every journey holding two names, beside the recorded
/// one: live unless `archived`.
fn second(host: &Host, archived: bool) {
    host.holds_another(|printer| {
        printer["id"] = json!(RECORDED + 1);
        printer["name"] = json!("bench spare");
        if archived {
            printer["archived_at"] = json!("2026-11-02T09:14:00.000000Z");
        }
    });
}

/// With nothing configured, and `Obico` holding the recorded printer and an
/// archived one, the first observation asks for the list — and its entry for
/// the live printer is that observation's read: the snapshot moved once
/// between it and the next read, and never again, reads scoring, which a read
/// compared with nothing could not. Every read after it is the live
/// printer's record; the archived one's is never asked for.
#[tokio::test(flavor = "multi_thread")]
async fn one_live_printer_is_found_and_scored_with_nothing_configured() {
    let token = minted("obico-token");
    let rest = Arc::new(Host::rest(&token).await);
    second(&rest, true);
    let (world, print_id) = watching(&rest, None, None, &token).await;

    until_received(&rest, 1).await;
    assert_eq!(paths(&rest), vec![LIST_PATH], "the first request");
    rest.scores(1, 0.0);
    until_received(&rest, 2).await;
    let detector = until_status(&world, print_id, "scoring_nothing_flagged").await;
    assert_eq!(detector["scoring_unread"], Value::Null, "{detector}");

    until_received(&rest, 4).await;
    let read = paths(&rest);
    assert!(
        read[1..].iter().all(|path| *path == record_path(RECORDED)),
        "a read after the search was not of the live printer's record: {read:?}"
    );
    world.server.stop().await;
}

/// With nothing configured and `Obico` holding no printer, nothing is read
/// and the detector stays unchecked, its reason saying there are none and
/// naming the setting; the list is asked again at each observation.
#[tokio::test(flavor = "multi_thread")]
async fn no_printer_in_obico_leaves_the_detector_unchecked_saying_so() {
    let token = minted("obico-token");
    let rest = Arc::new(Host::rest(&token).await);
    rest.holds_no_printer();
    let (world, print_id) = watching(&rest, None, None, &token).await;
    until_received(&rest, 2).await;

    let detector = status_detector(&world, print_id).await;
    assert_eq!(detector["status"], "unchecked", "{detector}");
    let unread = detector["scoring_unread"].as_str().unwrap_or_default();
    assert!(
        unread.contains("Obico lists 0 printers") && unread.contains("[obico] printer_id"),
        "the reason gives no count or no setting: {unread}"
    );
    assert!(
        paths(&rest).iter().all(|path| path == LIST_PATH),
        "a record was read with no printer to read: {:?}",
        paths(&rest)
    );
    world.server.stop().await;
}

/// With nothing configured and two live printers in `Obico`, neither is
/// guessed: the detector stays unchecked, its reason giving the count, each
/// printer's id and name, and the setting, and no record is read.
#[tokio::test(flavor = "multi_thread")]
async fn two_printers_leave_the_detector_unchecked_naming_each() {
    let token = minted("obico-token");
    let rest = Arc::new(Host::rest(&token).await);
    second(&rest, false);
    let (world, print_id) = watching(&rest, None, None, &token).await;
    until_received(&rest, 2).await;

    let detector = status_detector(&world, print_id).await;
    assert_eq!(detector["status"], "unchecked", "{detector}");
    let unread = detector["scoring_unread"].as_str().unwrap_or_default();
    for said in [
        "Obico lists 2 printers",
        "1 \"printobserver\"",
        "2 \"bench spare\"",
        "[obico] printer_id",
    ] {
        assert!(
            unread.contains(said),
            "the reason does not say {said}: {unread}"
        );
    }
    assert!(
        paths(&rest).iter().all(|path| path == LIST_PATH),
        "a printer's record was read though none was chosen: {:?}",
        paths(&rest)
    );
    world.server.stop().await;
}

/// A configured `[obico] printer_id` wins over searching: with two printers
/// in `Obico`, the list is never asked for and every read is the configured
/// printer's record.
#[tokio::test(flavor = "multi_thread")]
async fn a_configured_printer_wins_over_searching() {
    let token = minted("obico-token");
    let rest = Arc::new(Host::rest(&token).await);
    second(&rest, false);
    let (world, print_id) = watching(&rest, None, Some(RECORDED), &token).await;
    let scoring = keep_scoring(&rest);
    until_status(&world, print_id, "scoring_nothing_flagged").await;
    scoring.store(false, Ordering::SeqCst);

    let read = paths(&rest);
    assert!(
        !read.is_empty() && read.iter().all(|path| *path == record_path(RECORDED)),
        "a read was other than the configured printer's record: {read:?}"
    );
    world.server.stop().await;
}

/// A printer `Obico`'s webhook named wins over searching: with two printers
/// in `Obico`, the list is asked for until a body names one, and from then on
/// only that printer's record is read, and the print reads scoring.
#[tokio::test(flavor = "multi_thread")]
async fn a_printer_the_webhook_names_wins_over_searching() {
    let token = minted("obico-token");
    let rest = Arc::new(Host::rest(&token).await);
    second(&rest, false);
    let (world, print_id) = watching(&rest, None, None, &token).await;
    until_received(&rest, 1).await;

    let mut notification: Value = printobserver_types::serde_json::from_str(include_str!(
        "../../../printobserver-obico/samples/obico/printer-notification-about-a-print.json"
    ))
    .expect("the committed sample is JSON");
    notification["printer"]["id"] = json!(RECORDED);
    handled(&world, &notification).await;
    let scoring = keep_scoring(&rest);
    until_status(&world, print_id, "scoring_nothing_flagged").await;
    scoring.store(false, Ordering::SeqCst);

    // With two live printers a search reads no record, so the first record
    // read is the first made of the named printer; a search already on its
    // way when the body was handled may still land just before it.
    let read = paths(&rest);
    let named_from = read
        .iter()
        .position(|path| *path == record_path(RECORDED))
        .expect("the named printer's record was read");
    assert!(
        read[named_from..]
            .iter()
            .all(|path| *path == record_path(RECORDED)),
        "a read after the webhook named the printer was another: {read:?}"
    );
    world.server.stop().await;
}

/// A round of observation's requests, told apart from the next by the
/// interval between them: a round's requests are made together.
fn rounds(received: &[Request]) -> Vec<Vec<String>> {
    let gap = Duration::from_millis(500);
    let mut rounds: Vec<Vec<String>> = Vec::new();
    let mut last: Option<Instant> = None;
    for request in received {
        match rounds.last_mut() {
            Some(round) if last.is_some_and(|previous| request.at - previous < gap) => {
                round.push(request.path().to_owned());
            }
            _ => rounds.push(vec![request.path().to_owned()]),
        }
        last = Some(request.at);
    }
    rounds
}

/// A found printer is searched for once and then read, and searched for
/// again only after its record answers not found — here because it was
/// removed from `Obico` and added again under a new id. Every request the
/// host receives is counted from the first observation, and beside it a
/// server whose `[obico] printer_id` is configured is counted the same way:
/// every interval of the one holds exactly the requests every interval of
/// the other holds, the search standing in the place of a record read and
/// never beside it.
#[tokio::test(flavor = "multi_thread")]
async fn a_found_printer_is_searched_for_again_only_after_its_record_is_not_found() {
    const MOVED: i64 = RECORDED + 7;
    let token = minted("obico-token");
    let found = Arc::new(Host::rest(&token).await);
    let named = Arc::new(Host::rest(&token).await);
    let (found_world, _) = watching(&found, None, None, &token).await;
    let (named_world, _) = watching(&named, None, Some(RECORDED), &token).await;
    let found_scoring = keep_scoring(&found);
    let named_scoring = keep_scoring(&named);

    until_received(&found, 5).await;
    found.answer(|answer| answer["id"] = json!(MOVED));
    let moved_after = found.received().len();
    until_received(&found, moved_after + 5).await;
    until_received(&named, 10).await;
    found_scoring.store(false, Ordering::SeqCst);
    named_scoring.store(false, Ordering::SeqCst);
    found_world.server.stop().await;
    named_world.server.stop().await;

    let named_rounds = rounds(&named.received());
    let found_rounds = rounds(&found.received());
    assert!(
        named_rounds.iter().all(|round| round.len() == 1),
        "the configured server's intervals: {named_rounds:?}"
    );
    assert!(
        found_rounds.iter().all(|round| round.len() == 1),
        "an interval held a request beside its read: {found_rounds:?}"
    );
    let read = paths(&found);
    let searches: Vec<usize> = read
        .iter()
        .enumerate()
        .filter(|(_, path)| *path == LIST_PATH)
        .map(|(at, _)| at)
        .collect();
    assert_eq!(searches.len(), 2, "the searches made: {read:?}");
    assert_eq!(searches[0], 0, "the first request was no search: {read:?}");
    let again = searches[1];
    assert!(
        read[1..again]
            .iter()
            .all(|path| *path == record_path(RECORDED))
            && again > moved_after
            && read[again - 1] == record_path(RECORDED),
        "the search was made again before a record answered not found: {read:?}"
    );
    assert!(
        read[again + 1..]
            .iter()
            .all(|path| *path == record_path(MOVED))
            && read.len() > again + 1,
        "the printer found again was not the one read after it: {read:?}"
    );
}

/// A server reading `Obico`'s REST API at `rest` under `token`, with the
/// printer configured when `printer_id` is, and no print open: the printer
/// stands idle, and what it was asked so far is forgotten.
async fn idle(rest: &Host, printer_id: Option<i64>, token: &str) -> World {
    let printer = RecordingPrinter::printing();
    printer.in_state(printobserver_printer_api::PrinterState::Operational);
    reading(rest, printer_id, token, printer).await
}

/// A server reading `Obico`'s REST API at `rest` under `token`, with the
/// printer configured when `printer_id` is, beside `printer`; what that
/// printer was asked so far is forgotten.
async fn reading(
    rest: &Host,
    printer_id: Option<i64>,
    token: &str,
    printer: Arc<RecordingPrinter>,
) -> World {
    let rest_url = rest.url();
    let token = token.to_owned();
    let world = World::configured(printer, StandInAgent::new(), move |document| {
        set(
            document,
            "supervisor.observation_interval_s",
            toml::Value::Integer(i64::try_from(INTERVAL_S).expect("a small interval")),
        );
        let mut obico = toml::Table::new();
        obico.insert("url".to_owned(), toml::Value::String(rest_url));
        obico.insert("access_token".to_owned(), toml::Value::String(token));
        if let Some(id) = printer_id {
            obico.insert("printer_id".to_owned(), toml::Value::Integer(id));
        }
        set(document, "obico", toml::Value::Table(obico));
    })
    .await;
    world.printer.forget();
    world
}

/// The check's own route, beneath the versioned prefix.
fn check_path() -> &'static str {
    operation(CHECK_DETECTOR).expect("the check is served").path
}

/// Ask the check as the operator.
async fn check(world: &World) -> Value {
    let (status, answer) = world.get(&world.url(check_path())).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    answer
}

/// The check asked the machine nothing and opened no print.
async fn touched_nothing(world: &World) {
    assert!(
        world.printer.calls().is_empty(),
        "the check asked the machine for something: {:?}",
        world.printer.calls()
    );
    let (_, prints) = world.get(&world.url("/prints")).await;
    assert_eq!(prints["prints"], json!([]), "a print was opened: {prints}");
}

/// A not-ready answer names a reason and a next step.
fn not_ready(answer: &Value) -> (&str, &str) {
    assert_eq!(answer["ready"], false, "{answer}");
    let reason = answer["reason"].as_str().unwrap_or_default();
    let next_step = answer["next_step"].as_str().unwrap_or_default();
    assert!(
        !reason.is_empty() && !next_step.is_empty(),
        "a not-ready answer said nothing to do: {answer}"
    );
    (reason, next_step)
}

/// With no print open and nothing configured, the check finds the one live
/// printer `Obico` lists and reads its record: ready, the printer and
/// `found`. Each check after it reads that record again, for its own answer;
/// when that read fails, the answer is not ready, naming the printer; and a
/// failure that is not "not found" keeps it found, so once `Obico` answers
/// again the next check reads its record without searching.
#[tokio::test(flavor = "multi_thread")]
async fn the_check_finds_the_printer_and_reads_its_record_each_time() {
    let token = minted("obico-token");
    let rest = Host::rest(&token).await;
    second(&rest, true);
    let world = idle(&rest, None, &token).await;

    let answer = check(&world).await;
    assert_eq!(
        answer,
        json!({
            "ready": true,
            "printer_id": RECORDED,
            "printer_source": "found",
            "reason": null,
            "next_step": null,
        })
    );
    assert_eq!(
        paths(&rest),
        vec![LIST_PATH.to_owned(), record_path(RECORDED)]
    );
    for checked in 1..=2 {
        let before = rest.received().len();
        assert_eq!(check(&world).await["ready"], true);
        assert_eq!(
            paths(&rest)[before..],
            [record_path(RECORDED)],
            "check {checked} after the first did not read the record anew"
        );
    }

    rest.answers(Mood::BreakingOff);
    let answer = check(&world).await;
    let (reason, _) = not_ready(&answer);
    assert_eq!(answer["printer_id"], RECORDED, "{answer}");
    assert_eq!(answer["printer_source"], "found", "{answer}");
    assert!(reason.contains("record could not be read"), "{reason}");

    rest.answers(Mood::Answering);
    let before = rest.received().len();
    let answer = check(&world).await;
    assert_eq!(answer["ready"], true, "{answer}");
    assert_eq!(answer["printer_source"], "found", "{answer}");
    assert_eq!(
        paths(&rest)[before..],
        [record_path(RECORDED)],
        "the check after a broken read searched again"
    );
    touched_nothing(&world).await;
    world.server.stop().await;
}

/// `Obico` answering a status that is neither success, a refusal nor "not
/// found" is not ready, naming the status and pointing at `[obico] url`.
#[tokio::test(flavor = "multi_thread")]
async fn an_unexpected_status_from_obico_is_not_ready() {
    let token = minted("obico-token");
    let rest = Host::rest(&token).await;
    let world = idle(&rest, Some(RECORDED), &token).await;
    rest.answers(Mood::Failing);

    let answer = check(&world).await;
    let (reason, next_step) = not_ready(&answer);
    assert_eq!(answer["printer_source"], "configured", "{answer}");
    assert!(reason.contains("500"), "{reason}");
    assert!(next_step.contains("names Obico itself"), "{next_step}");
    world.server.stop().await;
}

/// A configured printer is checked as `configured`, and a printer the
/// webhook named, with none configured, as `webhook` — each read anew.
#[tokio::test(flavor = "multi_thread")]
async fn the_check_names_where_a_named_printer_came_from() {
    let token = minted("obico-token");
    let rest = Host::rest(&token).await;
    second(&rest, false);
    let configured = idle(&rest, Some(RECORDED + 1), &token).await;
    let answer = check(&configured).await;
    assert_eq!(answer["ready"], true, "{answer}");
    assert_eq!(answer["printer_id"], RECORDED + 1, "{answer}");
    assert_eq!(answer["printer_source"], "configured", "{answer}");
    assert_eq!(paths(&rest), vec![record_path(RECORDED + 1)]);
    touched_nothing(&configured).await;
    configured.server.stop().await;

    let rest = Host::rest(&token).await;
    second(&rest, false);
    let named = idle(&rest, None, &token).await;
    let mut notification: Value = printobserver_types::serde_json::from_str(include_str!(
        "../../../printobserver-obico/samples/obico/printer-notification-about-a-print.json"
    ))
    .expect("the committed sample is JSON");
    notification["printer"]["id"] = json!(RECORDED);
    handled(&named, &notification).await;
    let answer = check(&named).await;
    assert_eq!(answer["ready"], true, "{answer}");
    assert_eq!(answer["printer_id"], RECORDED, "{answer}");
    assert_eq!(answer["printer_source"], "webhook", "{answer}");
    assert_eq!(paths(&rest), vec![record_path(RECORDED)]);
    named.server.stop().await;
}

/// With two live printers in `Obico` and none named, the check is not ready,
/// naming no printer, its reason giving the count and each printer's id and
/// name, and its next step the setting; and with none, the same, saying there
/// are none.
#[tokio::test(flavor = "multi_thread")]
async fn the_check_refuses_to_guess_with_no_printer_or_two() {
    let token = minted("obico-token");
    let rest = Host::rest(&token).await;
    second(&rest, false);
    let world = idle(&rest, None, &token).await;

    let answer = check(&world).await;
    let (reason, next_step) = not_ready(&answer);
    assert_eq!(answer["printer_id"], Value::Null, "{answer}");
    assert_eq!(answer["printer_source"], "none", "{answer}");
    for said in ["2 printers", "1 \"printobserver\"", "2 \"bench spare\""] {
        assert!(
            reason.contains(said),
            "the reason does not say {said}: {reason}"
        );
    }
    assert!(next_step.contains("[obico] printer_id"), "{next_step}");
    assert_eq!(paths(&rest), vec![LIST_PATH]);
    touched_nothing(&world).await;

    rest.holds_no_printer();
    let answer = check(&world).await;
    let (reason, next_step) = not_ready(&answer);
    assert_eq!(answer["printer_source"], "none", "{answer}");
    assert!(reason.contains("Obico lists 0 printers"), "{reason}");
    assert!(next_step.contains("[obico] printer_id"), "{next_step}");
    assert_eq!(paths(&rest), vec![LIST_PATH, LIST_PATH]);
    world.server.stop().await;
}

/// A list `Obico` would not send — not a list, an entry missing a field, an
/// identifier no printer has, or one printer whose record is not one — finds
/// nothing: the check is not ready, saying so and pointing at `[obico] url`,
/// and the observation's status says why nothing is read.
#[tokio::test(flavor = "multi_thread")]
async fn a_list_obico_would_not_send_finds_no_printer() {
    let token = minted("obico-token");
    let rest = Host::rest(&token).await;
    let world = idle(&rest, None, &token).await;
    let mut unscored = rest.served();
    unscored["normalized_p"] = json!("not a score");
    for listing in [
        json!({"results": [rest.served()]}),
        json!([{"id": RECORDED}]),
        json!([{"id": 0, "name": "zero", "archived_at": null}]),
        json!([
            {"id": 0, "name": "zero", "archived_at": null},
            {"id": RECORDED + 1, "name": "bench spare", "archived_at": null},
        ]),
        json!([unscored]),
    ] {
        rest.lists(listing.clone());
        let answer = check(&world).await;
        let (reason, next_step) = not_ready(&answer);
        assert_eq!(answer["printer_source"], "none", "{listing}: {answer}");
        assert!(
            reason.contains("not Obico's list of printers"),
            "{listing}: {reason}"
        );
        assert!(
            next_step.contains("names Obico itself"),
            "{listing}: {next_step}"
        );
    }
    assert!(
        paths(&rest).iter().all(|path| path == LIST_PATH),
        "a record was read from a list no Obico sends: {:?}",
        paths(&rest)
    );

    world
        .printer
        .in_state(printobserver_printer_api::PrinterState::Printing);
    let print_id = world.open_print().await;
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let detector = status_detector(&world, print_id).await;
        let unread = detector["scoring_unread"].as_str().unwrap_or_default();
        if unread.contains("not Obico's list of printers") {
            assert_eq!(detector["status"], "unchecked", "{detector}");
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the status never said why nothing is read: {detector}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    world.server.stop().await;
}

/// A printer the check found whose record is then not found — removed from
/// `Obico` and added again under another id — answers not ready, naming it
/// and saying to check it is still in `Obico`; the next check searches again
/// and finds it under its new id.
#[tokio::test(flavor = "multi_thread")]
async fn a_found_printer_whose_record_is_gone_is_found_again_at_the_next_check() {
    const MOVED: i64 = RECORDED + 4;
    let token = minted("obico-token");
    let rest = Host::rest(&token).await;
    let world = idle(&rest, None, &token).await;
    assert_eq!(check(&world).await["printer_source"], "found");

    rest.answer(|answer| answer["id"] = json!(MOVED));
    let answer = check(&world).await;
    let (reason, next_step) = not_ready(&answer);
    assert_eq!(answer["printer_id"], RECORDED, "{answer}");
    assert_eq!(answer["printer_source"], "found", "{answer}");
    assert!(reason.contains("404"), "{reason}");
    assert!(next_step.contains("still in Obico"), "{next_step}");

    let answer = check(&world).await;
    assert_eq!(answer["ready"], true, "{answer}");
    assert_eq!(answer["printer_id"], MOVED, "{answer}");
    assert_eq!(answer["printer_source"], "found", "{answer}");
    assert_eq!(
        paths(&rest),
        vec![
            LIST_PATH.to_owned(),
            record_path(RECORDED),
            record_path(RECORDED),
            LIST_PATH.to_owned(),
            record_path(MOVED),
        ]
    );
    touched_nothing(&world).await;
    world.server.stop().await;
}

/// A printer the check found before a print is the one that print's
/// observations read: once a print opens, every read is its record, the list
/// is never asked again, and the print reads scoring.
#[tokio::test(flavor = "multi_thread")]
async fn a_printer_the_check_found_is_the_one_observations_read() {
    let token = minted("obico-token");
    let rest = Arc::new(Host::rest(&token).await);
    second(&rest, true);
    let world = idle(&rest, None, &token).await;
    assert_eq!(check(&world).await["printer_source"], "found");
    let checked = rest.received().len();

    world
        .printer
        .in_state(printobserver_printer_api::PrinterState::Printing);
    let print_id = world.open_print().await;
    let scoring = keep_scoring(&rest);
    until_status(&world, print_id, "scoring_nothing_flagged").await;
    scoring.store(false, Ordering::SeqCst);

    let read = paths(&rest);
    assert!(
        read.len() > checked
            && read[checked..]
                .iter()
                .all(|path| *path == record_path(RECORDED)),
        "an observation after the check searched again or read another printer: {read:?}"
    );
    world.server.stop().await;
}

/// `Obico` down, and `Obico` refusing the token, each answer not ready with
/// no printer known, saying what failed and what to do about it.
#[tokio::test(flavor = "multi_thread")]
async fn the_check_says_when_obico_is_down_or_refuses_the_token() {
    let token = minted("obico-token");
    let rest = Host::rest(&token).await;
    let refused = idle(&rest, None, "a-token-obico-never-issued").await;
    let answer = check(&refused).await;
    let (reason, next_step) = not_ready(&answer);
    assert_eq!(answer["printer_source"], "none", "{answer}");
    assert!(reason.contains("403"), "{reason}");
    assert!(next_step.contains("[obico] access_token"), "{next_step}");
    touched_nothing(&refused).await;
    refused.server.stop().await;

    let down = idle(&rest, None, &token).await;
    rest.stop();
    let answer = check(&down).await;
    let (reason, next_step) = not_ready(&answer);
    assert_eq!(answer["printer_id"], Value::Null, "{answer}");
    assert_eq!(answer["printer_source"], "none", "{answer}");
    assert!(reason.contains("could not be reached"), "{reason}");
    assert!(next_step.contains("Obico is running"), "{next_step}");
    touched_nothing(&down).await;
    down.server.stop().await;
}

/// A server with no `Obico` API configured answers not ready, saying the
/// record is never read and which settings would read it.
#[tokio::test(flavor = "multi_thread")]
async fn the_check_says_when_no_obico_api_is_configured() {
    let world = World::open().await;
    let answer = check(&world).await;
    let (_, next_step) = not_ready(&answer);
    assert_eq!(answer["printer_source"], "none", "{answer}");
    assert!(next_step.contains("access_token"), "{next_step}");
    world.server.stop().await;
}

/// A supervision turn's credential is refused the check, naming its session:
/// the check names no print, and a turn's credential reaches its own print
/// alone. The machine is printing, so the print the turn is about stays open
/// however long the alert takes to start it.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_credential_is_refused_the_check() {
    let token = minted("obico-token");
    let rest = Host::rest(&token).await;
    let world = reading(&rest, Some(RECORDED), &token, RecordingPrinter::printing()).await;
    let (print_id, pass) = held_turn(&world).await;

    let (status, refused) = sent(presenting(&pass.credential).get(world.url(check_path()))).await;

    assert_eq!(status, reqwest::StatusCode::FORBIDDEN, "{refused}");
    let said = refused["error"].as_str().unwrap_or_default();
    assert!(
        said.contains(&session_of(print_id)) && said.contains("a check of the failure detector"),
        "the refusal names neither the turn nor what it asked for: {said}"
    );
    world.agent.release_turns();
    world.server.stop().await;
}
