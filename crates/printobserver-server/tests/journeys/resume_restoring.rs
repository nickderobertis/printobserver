//! After a resume printobserver puts back what the stop may have reset, and
//! says exactly what it sent; before a resume made through it, it checks that
//! the printer is ready.
//!
//! Driven through the real server against the scripted `OctoPrint`: the
//! bench, its synthetic PETG file sliced at 250 C and what it observes are in
//! `support/correcting.rs`, and the whole recovery at the printer's screen
//! drives the stand-in firmware of `support/stalling_firmware.rs` through
//! `printer_stopping.rs`'s bench. Every terminal line the printer sends is
//! synthetic and declared in `support/printer_stop_fixture.rs`, but for the
//! excerpts recorded from a real print that file declares as recorded. The
//! G-code lines below are synthetic too, written in `PrusaSlicer`'s syntax.
//!
//! What is asserted is what a client and the machine observe: the answer to
//! each request, the `resume_restored` record and the check before a resume,
//! and every line the scripted printer received, in the order it received
//! them. A printer that clears its chamber target, its chamber fans' mode and
//! its input shaping when its serial data stops is modelled from what it
//! received ([`Holds`]), as Prusa's firmware 6.8.1 source says it behaves.

use std::time::Duration;

use printobserver_core::{Clock as _, NOZZLE_HEAT_WAIT};
use printobserver_octoprint::standin::HeatOrSpeed;
use printobserver_types::Timestamp;
use printobserver_types::serde_json::{Value, json};

use crate::correcting::{Bench, FILE_C, Setup, assert_c, decided};
use crate::printer_stop_fixture::{
    BUSY_PAUSED_FOR_USER, FIRST_FILE_LINE, HOST_PAUSE, HOST_PAUSED, HOST_RESUME, PARKED,
    RECORDED_CONTINUE, RECORDED_STALL, SENT_OWN_RESUME, STALL, temperatures,
};
use crate::world::set;

/// The operations beside the action vocabulary these journeys drive.
pub const DRIVEN_THERE: [&str; 1] = ["check_resume"];

/// Synthetic: the chamber target the file's start G-code sets.
const FILE_CHAMBER: &str = "M141 S35";

/// Synthetic: the file's start G-code handing the chamber's fans to the
/// firmware.
const FILE_FANS: &str = "M106 P3 R";

/// Synthetic: the file's input shaping for X, as `PrusaSlicer` writes it.
const FILE_SHAPING_X: &str = "M593 X T2 F49.4 D0.04";

/// Synthetic: the file's input shaping for Y.
const FILE_SHAPING_Y: &str = "M593 Y T2 F40.1 D0.05";

/// Synthetic: input shaping for Y whose frequency and damping no shaper can
/// hold.
const FILE_SHAPING_OUTSIDE: &str = "M593 Y T2 F-40.1 D1.5";

/// Synthetic: the file's own part-cooling fan, at 60%.
const FILE_PART_FAN: &str = "M106 S153";

/// Longer than the wait between the agent's correction and the resume it earns,
/// and far shorter than the wait for a nozzle to heat, in seconds.
const GRACE_S: i64 = 21;

/// How long a journey waits for what the server should do.
const PATIENCE: Duration = Duration::from_secs(25);

/// The way a print is stopped and carried on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// Paused and resumed in `OctoPrint`.
    Octoprint,
    /// Paused in `OctoPrint` and resumed through printobserver, approved.
    Printobserver,
    /// Stopped by the printer at its own screen and continued there.
    Screen,
}

/// Every route a resume can take.
const ROUTES: [Route; 3] = [Route::Octoprint, Route::Printobserver, Route::Screen];

/// A PETG print sliced at 250 C whose start G-code ends with `start`.
fn petg(start: &'static [&'static str]) -> Setup {
    Setup {
        start,
        ..Setup::petg()
    }
}

/// Grant the agent the flow and the chamber beside the nozzle, as every
/// install template does.
fn grant_the_agent_more(document: &mut toml::Value) {
    let words = [
        "pause",
        "set_feedrate_factor",
        "set_flowrate_factor",
        "set_tool_target_c",
        "set_fan_percent",
        "restore_chamber",
        "set_chamber_fan",
    ]
    .iter()
    .map(|kind| toml::Value::String((*kind).to_owned()))
    .collect();
    set(document, "safety.actions.agent", toml::Value::Array(words));
}

/// Where a journey stops the print, and where it moves on to.
fn places(bench: &Bench) -> (i64, i64) {
    (bench.gcode.in_layer(12), bench.gcode.in_layer(13))
}

/// The file's start lines going out, as `OctoPrint` sends a file's lines.
async fn file_starts(bench: &Bench, lines: &[&str]) {
    bench.octoprint.sends_from_file(lines);
    bench.polled(2).await;
}

/// A client's lines going out through `OctoPrint`, one by one.
async fn person_sends(bench: &Bench, lines: &[&str]) {
    for line in lines {
        bench.sent_by_a_client(line);
    }
    bench.polled(2).await;
}

/// Stop the print the way `route` is then carried on from, at `at`.
async fn stopped(bench: &Bench, route: Route, at: i64) {
    match route {
        Route::Octoprint | Route::Printobserver => {
            bench.reports("Pausing", at).await;
            bench.reports("Paused", at).await;
        }
        Route::Screen => {
            let before = bench.events("printer_stop_reached").await.len();
            bench.at(at).await;
            bench
                .octoprint
                .pushes_logs(&[STALL, BUSY_PAUSED_FOR_USER, PARKED]);
            bench.until("printer_stop_reached", before + 1).await;
        }
    }
}

/// Carry the print on the way `route` does, at `at`, answering the resume's
/// answer when printobserver sent it.
async fn carried_on(bench: &Bench, route: Route, at: i64) -> Option<Value> {
    match route {
        Route::Octoprint => {
            bench.reports("Resuming", at).await;
            bench.reports("Printing", at).await;
            None
        }
        Route::Printobserver => {
            let answer = bench
                .operator("resume", json!({ "user_approved": true }))
                .await;
            assert_eq!(decided(&answer), "accepted", "{answer}");
            bench.reports("Printing", at).await;
            Some(answer)
        }
        Route::Screen => {
            bench.at(at).await;
            None
        }
    }
}

/// Move the print on to `to` and answer the `resume_restored` the move
/// settles, with how many lines the printer had received before it moved.
async fn moved_on(bench: &Bench, to: i64) -> (Value, usize) {
    let restored = bench.events("resume_restored").await.len();
    let received = bench.octoprint.printer_received().len();
    bench.at(to).await;
    let written = bench.until("resume_restored", restored + 1).await;
    (written[restored]["payload"].clone(), received)
}

/// Stop, carry on and move on along one route, answering the
/// `resume_restored`, the lines the printer received before it moved, and
/// the resume's answer when printobserver sent it.
async fn round_trip(bench: &Bench, route: Route) -> (Value, usize, Option<Value>) {
    let (at, to) = places(bench);
    stopped(bench, route, at).await;
    let answer = carried_on(bench, route, at).await;
    let (restored, received) = moved_on(bench, to).await;
    (restored, received, answer)
}

/// The check before a resume of the bench's print.
async fn check(bench: &Bench) -> Value {
    bench
        .get(&format!("/prints/{}/check_resume", bench.print_id))
        .await
}

/// One item of a record or a check, as `(setting, value, source)`.
fn item(entry: &Value) -> (String, Value, String) {
    (
        entry["setting"].as_str().unwrap_or_default().to_owned(),
        entry["value"].clone(),
        entry["source"].as_str().unwrap_or_default().to_owned(),
    )
}

/// The items of a record or a check, each as `(setting, value, source)`.
fn items(list: &Value) -> Vec<(String, Value, String)> {
    list.as_array()
        .unwrap_or_else(|| panic!("a list of items: {list}"))
        .iter()
        .map(item)
        .collect()
}

/// An item, as [`item`] reads it.
fn expected(setting: &str, value: Value, source: &str) -> (String, Value, String) {
    (setting.to_owned(), value, source.to_owned())
}

/// A temperature item's value.
fn celsius(value: f64) -> Value {
    json!({ "celsius": value })
}

/// A percentage item's value.
fn percent(value: f64) -> Value {
    json!({ "percent": value })
}

/// Every item's outcome, in order.
fn outcomes(restored: &Value) -> Vec<Value> {
    restored["items"]
        .as_array()
        .expect("the record lists its items")
        .iter()
        .map(|entry| entry["outcome"].clone())
        .collect()
}

/// How many of `lines` are `line`.
fn count(lines: &[String], line: &str) -> usize {
    lines.iter().filter(|held| held.as_str() == line).count()
}

/// The lines the printer received from `from` on.
fn received_since(bench: &Bench, from: usize) -> Vec<String> {
    bench.octoprint.printer_received()[from..].to_vec()
}

/// What a printer holds, folded from every line it received, in order. A
/// printer that clears its chamber target, its fans' mode and its input
/// shaping when its serial data stops is modelled by `stops`: the number of
/// lines it had received each time its serial data stopped.
#[derive(Debug, Clone, Default, PartialEq)]
struct Holds {
    /// The chamber's target, in degrees Celsius.
    chamber_c: Option<f64>,
    /// The chamber's fans: `R` for automatic, or their duty.
    fans: Option<String>,
    /// Input shaping, the last line for each axis.
    shaping: Vec<String>,
    /// The speed, in percent.
    speed: Option<f64>,
    /// The flow, in percent.
    flow: Option<f64>,
}

impl Holds {
    /// Fold the lines a printer received.
    fn of(lines: &[String], stops: &[usize]) -> Self {
        let mut holds = Self::default();
        for (at, line) in lines.iter().enumerate() {
            if stops.contains(&at) {
                holds.chamber_c = None;
                holds.fans = Some("R".to_owned());
                holds.shaping.clear();
            }
            let words: Vec<&str> = line.split_whitespace().collect();
            let value = |letter: char| {
                words
                    .iter()
                    .find_map(|word| word.strip_prefix(letter)?.parse::<f64>().ok())
            };
            match words.first().copied() {
                Some("M141") => holds.chamber_c = value('S'),
                Some("M106") if words.get(1) == Some(&"P3") => {
                    holds.fans = Some(words.get(2).copied().unwrap_or_default().to_owned());
                }
                Some("M593") => {
                    let axis = words.get(1).copied().unwrap_or_default();
                    holds.shaping.retain(|held| !held.contains(axis));
                    holds.shaping.push(line.clone());
                }
                Some("M220") => holds.speed = value('S'),
                Some("M221") => holds.flow = value('S'),
                _ => {}
            }
        }
        holds
    }
}

/// Wait until the scripted printer has received `count` nozzle targets and
/// speeds, answering them all.
async fn heat_and_speed_reach(bench: &Bench, count: usize) -> Vec<HeatOrSpeed> {
    bench.until_received(count).await
}

/// Wait until `wanted` holds of the bench, for at most [`PATIENCE`].
async fn until(waiting: &str, wanted: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !wanted() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "waited for {waiting}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Against a scripted printer that clears its chamber target, its fans' mode
/// and its input shaping when its serial data stops, a pause and resume in
/// `OctoPrint` ends with the printer holding what the file set; against one
/// whose `OctoPrint` pauses with the firmware's own pause, which keeps them,
/// it ends the same. In both, `resume_restored` lists each item once, with its
/// value, its source and its outcome.
#[tokio::test(flavor = "multi_thread")]
async fn a_printer_that_clears_or_keeps_its_chamber_and_shaping_ends_holding_the_files() {
    for keeps in [false, true] {
        let bench = Bench::printing(petg(&[
            FILE_CHAMBER,
            FILE_FANS,
            FILE_SHAPING_X,
            FILE_SHAPING_Y,
        ]))
        .await;
        bench.octoprint.has_heated_chamber(true);
        if keeps {
            bench.octoprint.pause_scripts(&["M601"], &["M602"]);
        }
        file_starts(
            &bench,
            &[FILE_CHAMBER, FILE_FANS, FILE_SHAPING_X, FILE_SHAPING_Y],
        )
        .await;
        let as_set = Holds::of(&bench.octoprint.printer_received(), &[]);
        let (at, to) = places(&bench);
        if keeps {
            let paused = bench.operator("pause", json!({})).await;
            assert_eq!(decided(&paused), "accepted", "{paused}");
            bench.octoprint.pushes_logs(&[HOST_PAUSED]);
        }
        // Serial data stops: without the firmware's own pause, the firmware
        // ends the print and clears what it held.
        let stopped_at = bench.octoprint.printer_received().len();
        stopped(&bench, Route::Octoprint, at).await;
        if keeps {
            bench.octoprint.pushes_logs(&[SENT_OWN_RESUME]);
        }
        carried_on(&bench, Route::Octoprint, at).await;
        if keeps {
            bench.octoprint.pushes_logs(&[HOST_RESUME]);
        }
        let (restored, _) = moved_on(&bench, to).await;
        let stops: Vec<usize> = if keeps { Vec::new() } else { vec![stopped_at] };
        let holds = Holds::of(&bench.octoprint.printer_received(), &stops);
        assert_eq!(holds.chamber_c, Some(35.0), "keeps {keeps}: {holds:?}");
        assert_eq!(holds.fans.as_deref(), Some("R"), "keeps {keeps}");
        assert_eq!(holds.shaping, as_set.shaping, "keeps {keeps}");
        assert_eq!(
            items(&restored["items"]),
            vec![
                expected("chamber_target", celsius(35.0), "file"),
                expected("chamber_fans", json!("automatic"), "file"),
                expected(
                    "input_shaping",
                    json!({ "input_shaping": {
                        "axis": "x", "shaper": 2, "frequency_hz": 49.4, "damping": 0.04
                    } }),
                    "file"
                ),
                expected(
                    "input_shaping",
                    json!({ "input_shaping": {
                        "axis": "y", "shaper": 2, "frequency_hz": 40.1, "damping": 0.05
                    } }),
                    "file"
                ),
            ],
            "keeps {keeps}: {restored}"
        );
        assert!(
            outcomes(&restored).iter().all(|outcome| outcome == "sent"),
            "{restored}"
        );
        let resumed = bench.events("print_resumed").await;
        assert_eq!(resumed.len(), 1);
        assert_eq!(restored["resumed_event_id"], resumed[0]["id"]);
    }
}

/// A file's input shaping whose frequency or damping no shaper can hold sets
/// nothing to put back: only the file's other axis is sent again, and no
/// command for that one reaches the printer after the print moves on.
#[tokio::test(flavor = "multi_thread")]
async fn a_files_shaping_no_shaper_can_hold_is_not_put_back() {
    let bench = Bench::printing(petg(&[FILE_SHAPING_X, FILE_SHAPING_OUTSIDE])).await;
    file_starts(&bench, &[FILE_SHAPING_X, FILE_SHAPING_OUTSIDE]).await;
    let (restored, received, _) = round_trip(&bench, Route::Octoprint).await;
    assert_eq!(
        items(&restored["items"]),
        vec![expected(
            "input_shaping",
            json!({ "input_shaping": {
                "axis": "x", "shaper": 2, "frequency_hz": 49.4, "damping": 0.04
            } }),
            "file"
        )],
        "{restored}"
    );
    assert!(
        outcomes(&restored).iter().all(|outcome| outcome == "sent"),
        "{restored}"
    );
    let after = received_since(&bench, received);
    assert_eq!(count(&after, FILE_SHAPING_X), 1, "{after:?}");
    assert!(
        after.iter().all(|line| !line.starts_with("M593 Y")),
        "{after:?}"
    );
}

/// A file's input shaping command sets only the values it gives: a later one
/// giving X a frequency alone keeps X's type and damping, and one naming no
/// axis gives both a damping and keeps the rest of each. What is put back is
/// each axis as the file left it, whole.
#[tokio::test(flavor = "multi_thread")]
async fn a_files_partial_shaping_commands_put_back_each_axis_whole() {
    const PARTIAL: [&str; 4] = [FILE_SHAPING_X, FILE_SHAPING_Y, "M593 X F45.5", "M593 D0.06"];
    let bench = Bench::printing(petg(&PARTIAL)).await;
    file_starts(&bench, &PARTIAL).await;
    let (restored, received, _) = round_trip(&bench, Route::Octoprint).await;
    assert_eq!(
        items(&restored["items"]),
        vec![
            expected(
                "input_shaping",
                json!({ "input_shaping": {
                    "axis": "x", "shaper": 2, "frequency_hz": 45.5, "damping": 0.06
                } }),
                "file"
            ),
            expected(
                "input_shaping",
                json!({ "input_shaping": {
                    "axis": "y", "shaper": 2, "frequency_hz": 40.1, "damping": 0.06
                } }),
                "file"
            ),
        ],
        "{restored}"
    );
    assert!(
        outcomes(&restored).iter().all(|outcome| outcome == "sent"),
        "{restored}"
    );
    let after = received_since(&bench, received);
    assert_eq!(count(&after, "M593 X T2 F45.5 D0.06"), 1, "{after:?}");
    assert_eq!(count(&after, "M593 Y T2 F40.1 D0.06"), 1, "{after:?}");
}

/// A person's chamber target of 30 C, chamber fans at 100% and speed of 80%,
/// sent through `OctoPrint` on a PETG print sliced at 250 C, are what is put
/// back — the nozzle going to 245 C — after a resume in `OctoPrint`, one
/// through printobserver and the printer's own Continue. With nothing sent
/// through `OctoPrint`, no speed and no flow is sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_persons_chamber_fans_and_speed_are_put_back_after_every_resume() {
    for route in ROUTES {
        let bench = Bench::printing(petg(&[FILE_CHAMBER, FILE_FANS])).await;
        bench.octoprint.has_heated_chamber(true);
        file_starts(&bench, &[FILE_CHAMBER, FILE_FANS]).await;
        person_sends(&bench, &["M141 S30", "M106 P3 S255", "M220 S80"]).await;
        let (restored, received, _) = round_trip(&bench, route).await;
        assert_eq!(
            items(&restored["items"]),
            vec![
                expected("chamber_target", celsius(30.0), "operator"),
                expected("chamber_fans", percent(100.0), "operator"),
                expected("speed", percent(80.0), "operator"),
                expected("nozzle", celsius(245.0), "speed_rule"),
            ],
            "{route:?}: {restored}"
        );
        let after = received_since(&bench, received);
        for line in ["M141 S30", "M106 P3 S255", "M220 S80", "M104 S245"] {
            assert_eq!(count(&after, line), 1, "{route:?} {line}: {after:?}");
        }
        assert_c(bench.nozzle(), 245.0, "{route:?}");
    }
    for route in ROUTES {
        let bench = Bench::printing(Setup::petg()).await;
        let (_, received, _) = round_trip(&bench, route).await;
        let after = received_since(&bench, received);
        assert!(
            after
                .iter()
                .all(|line| !line.starts_with("M220") && !line.starts_with("M221")),
            "{route:?}: {after:?}"
        );
    }
}

/// A flow of 95% a person set through `OctoPrint` before the stop is put back
/// after every route, received exactly once and only after the print moved
/// on, recorded as one flow item of 95%, `operator`, `sent`; the same flow set
/// by the agent through printobserver is put back alike, as the agent's.
#[tokio::test(flavor = "multi_thread")]
async fn a_flow_set_before_the_stop_is_put_back_once_after_every_resume() {
    for (route, by_agent) in ROUTES
        .iter()
        .flat_map(|route| [(*route, false), (*route, true)])
    {
        let bench = Bench::printing(Setup {
            edit: grant_the_agent_more,
            ..Setup::petg()
        })
        .await;
        if by_agent {
            let set = bench
                .agent("set_flowrate_factor", json!({ "factor": 0.95 }))
                .await;
            assert_eq!(decided(&set), "accepted", "{set}");
        } else {
            person_sends(&bench, &["M221 S95"]).await;
        }
        let set_at = bench.octoprint.printer_received().len();
        let (restored, received, _) = round_trip(&bench, route).await;
        let before_move = &bench.octoprint.printer_received()[set_at..received];
        assert_eq!(count(before_move, "M221 S95"), 0, "{route:?}");
        let after = received_since(&bench, received);
        assert_eq!(count(&after, "M221 S95"), 1, "{route:?}: {after:?}");
        let source = if by_agent { "agent" } else { "operator" };
        assert_eq!(
            items(&restored["items"]),
            vec![expected("flow", percent(95.0), source)],
            "{route:?}: {restored}"
        );
        assert_eq!(outcomes(&restored), vec![json!("sent")]);
    }
}

/// A flow the agent set whose `M221` the host's terminal shows only after a
/// minute of supervision has passed is still printobserver's own: it is put
/// back as the agent's, while a speed a client sends after it is put back as
/// the operator's.
///
/// The wait for that line is one on a real socket, so the minute the clock
/// steps meanwhile does not end it.
#[tokio::test(flavor = "multi_thread")]
async fn a_flow_shown_late_on_the_terminal_is_still_the_agents() {
    let bench = Bench::printing(Setup {
        edit: grant_the_agent_more,
        ..Setup::petg()
    })
    .await;
    bench.octoprint.holds_back_commands("M221");
    let set = bench
        .agent("set_flowrate_factor", json!({ "factor": 0.95 }))
        .await;
    assert_eq!(decided(&set), "accepted", "{set}");
    bench.clock.step(61);
    bench.octoprint.pushes_logs(&["Send: M221 S95"]);
    // Pushed lines are read in order, so once the client's speed after it is
    // recorded, the flow's own line has been read.
    bench.octoprint.sends_every_command();
    bench.sent_by_a_client("M220 S70");
    bench.until("nozzle_followed_speed", 1).await;

    let (restored, _, _) = round_trip(&bench, Route::Octoprint).await;
    let put_back = items(&restored["items"]);
    for wanted in [
        expected("flow", percent(95.0), "agent"),
        expected("speed", percent(70.0), "operator"),
    ] {
        assert!(put_back.contains(&wanted), "{wanted:?}: {restored}");
    }
}

/// With `OctoPrint`'s push channel down there is no terminal to show a
/// command going out, so a putting back the host accepted is recorded as
/// neither `sent` nor `dropped`: the file's chamber target and fans and a
/// person's flow are each `not_seen`, naming the channel, and the message names
/// them as not seen, says nothing of them not arriving and blames no setting of
/// `OctoPrint`'s.
#[tokio::test(flavor = "multi_thread")]
async fn a_putting_back_with_the_push_channel_down_is_never_recorded_sent() {
    let bench = Bench::printing(petg(&[FILE_CHAMBER])).await;
    bench.octoprint.has_heated_chamber(true);
    file_starts(&bench, &[FILE_CHAMBER]).await;
    person_sends(&bench, &["M221 S95"]).await;
    bench.octoprint.refuses_sockets(true);
    bench.octoprint.drops_sockets();
    bench.polled(3).await;

    let (at, to) = places(&bench);
    stopped(&bench, Route::Octoprint, at).await;
    carried_on(&bench, Route::Octoprint, at).await;
    bench.at(at + 11).await;
    let (restored, received) = moved_on(&bench, to).await;
    assert_eq!(
        items(&restored["items"]),
        vec![
            expected("chamber_target", celsius(35.0), "file"),
            expected("chamber_fans", json!("automatic"), "file"),
            expected("flow", percent(95.0), "operator"),
        ],
        "{restored}"
    );
    for outcome in outcomes(&restored) {
        let reason = outcome["not_seen"]["reason"].as_str().unwrap_or_default();
        assert!(reason.contains("push channel being down"), "{restored}");
    }
    let message = restored["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("chamber target") && message.contains("flow"),
        "{message}"
    );
    assert!(message.contains("not seen going out"), "{message}");
    assert!(!message.contains("did not reach"), "{message}");
    assert!(!message.contains("Heated chamber"), "{message}");
    // The host was asked, and accepted: what it did with them is unknown.
    let after = received_since(&bench, received);
    assert_eq!(count(&after, "M221 S95"), 1, "{after:?}");
}

/// A putting back whose record the store fails to write is written on a
/// later round, and is not run again: the person's flow reaches the printer
/// once, and one `resume_restored` holds it as `sent`.
#[tokio::test(flavor = "multi_thread")]
async fn a_putting_back_the_store_failed_to_write_down_is_written_and_not_sent_again() {
    let mut bench = Bench::printing(petg(&[])).await;
    bench.restart_refusing_once("append_resume_restored").await;
    person_sends(&bench, &["M221 S95"]).await;
    let (restored, received, _) = round_trip(&bench, Route::Octoprint).await;
    assert_eq!(
        items(&restored["items"]),
        vec![expected("flow", percent(95.0), "operator")],
        "{restored}"
    );
    assert_eq!(outcomes(&restored), vec![json!("sent")], "{restored}");
    bench.polled(4).await;
    assert_eq!(bench.events("resume_restored").await.len(), 1);
    let after = received_since(&bench, received);
    assert_eq!(count(&after, "M221 S95"), 1, "{after:?}");
}

/// The setting sent last is the one put back, at each pause. The file sets
/// the chamber target, its fans, the flow and the nozzle; a person sets each
/// again through `OctoPrint`; the first resume puts the person's back. Later
/// lines of the file set each again; the second puts back the file's later
/// chamber target, fans and flow and sends no nozzle. The same holds of the
/// speed. The check before each lists the same, and nothing replaced is sent.
#[tokio::test(flavor = "multi_thread")]
async fn the_setting_sent_last_is_the_one_put_back_at_each_pause() {
    let bench = Bench::printing(Setup {
        start: &[FILE_CHAMBER, FILE_FANS, "M221 S100"],
        layers: &[(30, "M141 S38"), (30, "M106 P3 R"), (30, "M221 S98")],
        ..Setup::petg()
    })
    .await;
    bench.octoprint.has_heated_chamber(true);
    file_starts(&bench, &[FILE_CHAMBER, FILE_FANS, "M221 S100", "M104 S250"]).await;
    person_sends(
        &bench,
        &["M141 S30", "M106 P3 S204", "M221 S95", "M104 S255"],
    )
    .await;
    let first = vec![
        expected("chamber_target", celsius(30.0), "operator"),
        expected("chamber_fans", percent(80.0), "operator"),
        expected("flow", percent(95.0), "operator"),
        expected("nozzle", celsius(255.0), "operator"),
    ];
    let (at, to) = places(&bench);
    stopped(&bench, Route::Octoprint, at).await;
    assert_eq!(items(&check(&bench).await["will_restore"]), first);
    carried_on(&bench, Route::Octoprint, at).await;
    let (restored, received) = moved_on(&bench, to).await;
    assert_eq!(items(&restored["items"]), first, "{restored}");
    assert_eq!(count(&received_since(&bench, received), "M104 S255"), 1);

    bench.at(bench.gcode.in_layer(30)).await;
    file_starts(&bench, &["M141 S38", "M106 P3 R", "M221 S98"]).await;
    bench.at(bench.gcode.in_layer(40)).await;
    file_starts(&bench, &["M104 S245"]).await;
    let second = vec![
        expected("chamber_target", celsius(38.0), "file"),
        expected("chamber_fans", json!("automatic"), "file"),
        expected("flow", percent(98.0), "file"),
    ];
    let (at, to) = (bench.gcode.in_layer(41), bench.gcode.in_layer(42));
    stopped(&bench, Route::Octoprint, at).await;
    assert_eq!(items(&check(&bench).await["will_restore"]), second);
    carried_on(&bench, Route::Octoprint, at).await;
    let (restored, received) = moved_on(&bench, to).await;
    assert_eq!(items(&restored["items"]), second, "{restored}");
    let after = received_since(&bench, received);
    assert!(
        after.iter().all(|line| !line.starts_with("M104")),
        "{after:?}"
    );
    for replaced in ["M141 S30", "M106 P3 S204", "M221 S95", "M104 S255"] {
        assert_eq!(count(&after, replaced), 0, "{replaced}: {after:?}");
    }

    // The speed: the file's, a person's, then the file's again.
    let bench = Bench::printing(Setup {
        start: &["M220 S90"],
        layers: &[(30, "M220 S95")],
        ..Setup::petg()
    })
    .await;
    file_starts(&bench, &["M220 S90"]).await;
    person_sends(&bench, &["M220 S80"]).await;
    let (at, to) = places(&bench);
    stopped(&bench, Route::Octoprint, at).await;
    let first = vec![
        expected("speed", percent(80.0), "operator"),
        expected("nozzle", celsius(245.0), "speed_rule"),
    ];
    assert_eq!(items(&check(&bench).await["will_restore"]), first);
    carried_on(&bench, Route::Octoprint, at).await;
    let (restored, _) = moved_on(&bench, to).await;
    assert_eq!(items(&restored["items"]), first, "{restored}");
    bench.at(bench.gcode.in_layer(30)).await;
    file_starts(&bench, &["M220 S95"]).await;
    let (at, to) = (bench.gcode.in_layer(31), bench.gcode.in_layer(32));
    stopped(&bench, Route::Octoprint, at).await;
    // The file has set the nozzle to 235 C by here, and the slowed print
    // followed it to 230 C: back at 95%, the nozzle goes first.
    let second = vec![
        expected("nozzle", celsius(235.0), "speed_rule"),
        expected("speed", percent(95.0), "file"),
    ];
    assert_eq!(items(&check(&bench).await["will_restore"]), second);
    carried_on(&bench, Route::Octoprint, at).await;
    let (restored, received) = moved_on(&bench, to).await;
    assert_eq!(items(&restored["items"]), second, "{restored}");
    assert_eq!(count(&received_since(&bench, received), "M220 S80"), 0);
}

/// Speed and nozzle go back as a pair: PETG sliced at 250 C, slowed to 60% by
/// a raw `M220` with the nozzle left at 250 C, is put back to 60% and 240 C,
/// the reason in the item's note and the message. A nozzle target a person
/// set is put back as it was, the message saying it does not match the
/// speed; a material with no entry keeps its target and the message says so.
/// The check before lists the same values and notes.
#[tokio::test(flavor = "multi_thread")]
async fn speed_and_nozzle_go_back_as_a_pair() {
    let cases: [(Setup, &[&str], f64, &str, &str); 3] = [
        (
            Setup::petg(),
            &["M220 S60"],
            240.0,
            "speed_rule",
            "PETG at 60% speed prints 10 C cooler than the file's 250 C.",
        ),
        (
            Setup::petg(),
            &["M104 S255", "M220 S60"],
            255.0,
            "operator",
            "does not match 60% speed: the speed rule would give 240 C",
        ),
        (
            Setup::pla(),
            &["M220 S60"],
            215.0,
            "file",
            "printobserver's speed rule has no entry for PLA",
        ),
    ];
    for (setup, sent, nozzle_c, source, said) in cases {
        let bench = Bench::printing(setup).await;
        person_sends(&bench, sent).await;
        let (at, to) = places(&bench);
        stopped(&bench, Route::Octoprint, at).await;
        let checked = check(&bench).await;
        let plan = &checked["will_restore"];
        // A nozzle hotter than the one the printer holds goes first, and a
        // cooler one after the speed.
        let mut listed = items(plan);
        listed.sort_by(|left, right| left.0.cmp(&right.0));
        assert_eq!(
            listed,
            vec![
                expected("nozzle", celsius(nozzle_c), source),
                expected("speed", percent(60.0), "operator"),
            ],
            "{checked}"
        );
        let nozzle_at = usize::from(plan[0]["setting"] != "nozzle");
        assert!(
            plan[nozzle_at]["note"]
                .as_str()
                .is_some_and(|note| note.contains(said)),
            "{plan}"
        );
        assert!(
            checked["message"]
                .as_str()
                .is_some_and(|m| m.contains(said))
        );
        carried_on(&bench, Route::Octoprint, at).await;
        let (restored, _) = moved_on(&bench, to).await;
        assert_eq!(items(&restored["items"]), items(plan), "{restored}");
        assert_eq!(
            restored["items"][nozzle_at]["note"],
            plan[nozzle_at]["note"]
        );
        assert!(
            restored["message"]
                .as_str()
                .is_some_and(|message| message.contains(said)),
            "{restored}"
        );
        assert_c(bench.nozzle(), nozzle_c, "the nozzle the printer holds");
    }
}

/// A lower nozzle target the agent set, still standing, is kept: at 80%,
/// where the rule gives 245 C, the agent's 242 C; and, with
/// `nozzle_below_file_c` at 15, at 60%, where it gives 240 C, the agent's
/// 235 C. After every route the printer ends at that target and that speed,
/// and receives no higher target from printobserver after the resume.
#[tokio::test(flavor = "multi_thread")]
async fn a_lower_target_the_agent_set_is_kept() {
    for route in ROUTES {
        for (factor, agents_c, below) in [(0.8, 242.0, None), (0.6, 235.0, Some(15))] {
            let bench = Bench::printing(Setup {
                edit: if below.is_some() {
                    |document| {
                        let table: toml::Value =
                            toml::from_str("nozzle_below_file_c = 15\nfeedrate_min = 0.6")
                                .expect("the table parses");
                        set(document, "safety.agent_correction", table);
                    }
                } else {
                    |_| {}
                },
                ..Setup::petg()
            })
            .await;
            let sped = bench
                .operator("set_feedrate_factor", json!({ "factor": factor }))
                .await;
            assert_eq!(decided(&sped), "accepted", "{sped}");
            let lowered = bench
                .agent(
                    "set_tool_target_c",
                    json!({ "tool": 0, "target_c": agents_c }),
                )
                .await;
            assert_eq!(decided(&lowered), "accepted", "{lowered}");
            bench.octoprint.tools_read(agents_c);
            let (at, to) = places(&bench);
            stopped(&bench, route, at).await;
            let checked = check(&bench).await;
            assert!(
                items(&checked["will_restore"]).contains(&expected(
                    "nozzle",
                    celsius(agents_c),
                    "agent"
                )),
                "{checked}"
            );
            let resumed_at = bench.octoprint.heat_and_speed().len();
            carried_on(&bench, route, at).await;
            let (restored, _) = moved_on(&bench, to).await;
            let nozzles: Vec<&Value> = restored["items"]
                .as_array()
                .expect("items")
                .iter()
                .filter(|entry| entry["setting"] == "nozzle")
                .collect();
            assert_eq!(nozzles.len(), 1, "{restored}");
            assert_eq!(
                item(nozzles[0]),
                expected("nozzle", celsius(agents_c), "agent")
            );
            assert_eq!(nozzles[0]["outcome"], "sent");
            assert_c(bench.nozzle(), agents_c, "{route:?}");
            let after = &bench.octoprint.heat_and_speed()[resumed_at..];
            assert!(
                after.iter().all(|sent| match sent {
                    HeatOrSpeed::Nozzle { target_c } => *target_c <= agents_c,
                    HeatOrSpeed::Speed { .. } => true,
                }),
                "{route:?}: {after:?}"
            );
            assert_eq!(
                Holds::of(&bench.octoprint.printer_received(), &[]).speed,
                Some(factor * 100.0)
            );
        }
    }
}

/// A nozzle target set on its own is put back on its own: a person's 255 C
/// through `OctoPrint`, and in another run the agent's 242 C, with no `M220`
/// sent, after every route — listed by the check before, received once after
/// the print moves on, with no speed. One only the file set sends nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_nozzle_target_set_on_its_own_is_put_back_on_its_own() {
    for route in ROUTES {
        for (by, target_c) in [("operator", 255.0), ("agent", 242.0), ("file", FILE_C)] {
            let bench = Bench::printing(Setup::petg()).await;
            file_starts(&bench, &["M104 S250"]).await;
            match by {
                "operator" => person_sends(&bench, &["M104 S255"]).await,
                "agent" => {
                    let set = bench
                        .agent("set_tool_target_c", json!({ "tool": 0, "target_c": 242.0 }))
                        .await;
                    assert_eq!(decided(&set), "accepted", "{set}");
                    bench.octoprint.tools_read(242.0);
                }
                _ => {}
            }
            let (at, to) = places(&bench);
            stopped(&bench, route, at).await;
            let planned = items(&check(&bench).await["will_restore"]);
            carried_on(&bench, route, at).await;
            let (restored, received) = moved_on(&bench, to).await;
            let after = received_since(&bench, received);
            assert!(
                after.iter().all(|line| !line.starts_with("M220")),
                "{after:?}"
            );
            if by == "file" {
                assert!(planned.is_empty(), "{planned:?}");
                assert_eq!(items(&restored["items"]), Vec::new());
                assert!(after.iter().all(|line| !line.starts_with("M104")));
                continue;
            }
            let wanted = vec![expected("nozzle", celsius(target_c), by)];
            assert_eq!(planned, wanted, "{route:?} {by}");
            assert_eq!(items(&restored["items"]), wanted, "{restored}");
            assert_eq!(outcomes(&restored), vec![json!("sent")]);
            assert_eq!(count(&after, &format!("M104 S{target_c:.0}")), 1);
        }
    }
}

/// The agent's chamber fans at 80%, not expired when the print moves on, are
/// put back at 80% as the agent's. Where that hold, or a temporary part-fan
/// setting, runs out during the stop, the printer receives nothing for it
/// until the print moves on, and then the value that stood before it, once.
#[tokio::test(flavor = "multi_thread")]
async fn the_agents_fans_are_put_back_and_one_that_ran_out_ends_after_the_move() {
    let bench = Bench::printing(Setup {
        edit: grant_the_agent_more,
        ..petg(&[FILE_FANS])
    })
    .await;
    file_starts(&bench, &[FILE_FANS]).await;
    let held = bench
        .agent(
            "set_chamber_fan",
            json!({ "percent": 80.0, "duration_s": 3600 }),
        )
        .await;
    assert_eq!(decided(&held), "accepted", "{held}");
    let (restored, received, _) = round_trip(&bench, Route::Octoprint).await;
    assert_eq!(
        items(&restored["items"]),
        vec![expected("chamber_fans", percent(80.0), "agent")]
    );
    assert_eq!(count(&received_since(&bench, received), "M106 P3 S204"), 1);

    let bench = Bench::printing(Setup {
        edit: grant_the_agent_more,
        ..petg(&[FILE_FANS, FILE_PART_FAN])
    })
    .await;
    file_starts(&bench, &[FILE_FANS, FILE_PART_FAN]).await;
    for (action, fields) in [
        (
            "set_chamber_fan",
            json!({ "percent": 80.0, "duration_s": 60 }),
        ),
        (
            "set_fan_percent",
            json!({ "percent": 30.0, "duration_s": 60 }),
        ),
    ] {
        let set = bench.agent(action, fields).await;
        assert_eq!(decided(&set), "accepted", "{set}");
    }
    let (at, to) = places(&bench);
    stopped(&bench, Route::Octoprint, at).await;
    let stood = bench.octoprint.printer_received().len();
    bench.clock.step(61);
    bench.polled(6).await;
    carried_on(&bench, Route::Octoprint, at).await;
    assert_eq!(
        bench.octoprint.printer_received().len(),
        stood,
        "something was sent before the print moved on"
    );
    assert!(bench.events("intervention_expired").await.is_empty());
    let (restored, received) = moved_on(&bench, to).await;
    assert_eq!(
        items(&restored["items"]),
        vec![expected("chamber_fans", json!("automatic"), "file")]
    );
    let expired = bench.until("intervention_expired", 2).await;
    for record in &expired {
        assert_eq!(record["payload"]["outcome"], "restored", "{record}");
    }
    until("the part fan to go back", || {
        count(&received_since(&bench, received), FILE_PART_FAN) == 1
    })
    .await;
    let after = received_since(&bench, received);
    assert_eq!(count(&after, FILE_FANS), 1, "{after:?}");
    assert_eq!(count(&after, FILE_PART_FAN), 1, "{after:?}");
}

/// A slow-down that runs out during a stop does not start the print cold:
/// stopped with a temporary 80% and the agent's temporary 240 C, both run out
/// while it stands, the printer receives nothing but the approved resume, and
/// starts again at 80% and 240 C; once it moves it receives 250 C, then 100%
/// with the nozzle at 245 C or more. Where the 250 C is refused, 100% is never
/// sent; where it is sent and the nozzle stays at 240 C, neither.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_down_that_runs_out_during_a_stop_does_not_start_the_print_cold() {
    for case in ["heats", "refused", "stays_cold"] {
        let bench = Bench::printing(Setup::petg()).await;
        let slowed = bench
            .agent(
                "set_feedrate_factor",
                json!({ "factor": 0.8, "duration_s": 60 }),
            )
            .await;
        assert_eq!(decided(&slowed), "accepted", "{slowed}");
        let lowered = bench
            .agent(
                "set_tool_target_c",
                json!({ "tool": 0, "target_c": 240.0, "duration_s": 60 }),
            )
            .await;
        assert_eq!(decided(&lowered), "accepted", "{lowered}");
        bench.octoprint.tools_read(240.0);
        let (at, to) = places(&bench);
        stopped(&bench, Route::Octoprint, at).await;
        let stood = (
            bench.octoprint.printer_received().len(),
            bench.octoprint.heat_and_speed().len(),
            bench.octoprint.job_requests().len(),
        );
        bench.clock.step(61);
        bench.polled(6).await;
        for (reads, ready) in [(235.0, true), (240.0, true), (234.0, false)] {
            bench.octoprint.tools_read(reads);
            bench.polled(2).await;
            let checked = check(&bench).await;
            assert_eq!(
                checked["nozzle"]["ready"],
                json!(ready),
                "{reads}: {checked}"
            );
        }
        bench.octoprint.tools_read(240.0);
        bench.polled(2).await;
        carried_on(&bench, Route::Printobserver, at).await;
        assert_eq!(
            (
                bench.octoprint.printer_received().len(),
                bench.octoprint.heat_and_speed().len(),
                bench.octoprint.job_requests().len(),
            ),
            (stood.0, stood.1, stood.2 + 1),
            "anything but the resume reached the printer during the stop"
        );
        assert_c(bench.nozzle(), 240.0, "the first move's nozzle");
        assert_eq!(
            Holds::of(&bench.octoprint.printer_received(), &[]).speed,
            Some(80.0),
            "the first move's speed"
        );
        if case == "refused" {
            bench.octoprint.refuses_tool_requests(true);
        }
        let restored_before = bench.events("resume_restored").await.len();
        bench.at(to).await;
        if case != "refused" {
            let sent = heat_and_speed_reach(&bench, stood.1 + 1).await;
            assert_eq!(sent[stood.1], HeatOrSpeed::Nozzle { target_c: 250.0 });
            bench.polled(3).await;
            assert_eq!(
                bench.octoprint.heat_and_speed().len(),
                stood.1 + 1,
                "sped up at 240 C"
            );
            if case == "heats" {
                bench.octoprint.tools_read(246.0);
            } else {
                clock_runs_until_restored(&bench, restored_before + 1).await;
            }
        }
        let restored =
            bench.until("resume_restored", restored_before + 1).await[restored_before]["payload"]
                .clone();
        assert_eq!(
            items(&restored["items"]),
            vec![
                expected("nozzle", celsius(250.0), "speed_rule"),
                expected("speed", percent(100.0), "file"),
            ],
            "{case}: {restored}"
        );
        what_the_slow_down_ended_in(
            case,
            &restored,
            &bench.octoprint.heat_and_speed()[stood.1..],
        );
    }
}

/// Let the clock run a second at a time, as it does at a printer, until
/// `count` `resume_restored` are recorded. The putting back starts its wait
/// for the nozzle only once its terminal has shown the nozzle target going
/// out, which is no moment this journey sees; one jump of the clock taken
/// before then would leave that wait measuring from after it, so time keeps
/// passing instead, and the wait runs out two minutes after it began.
async fn clock_runs_until_restored(bench: &Bench, count: usize) {
    // The wait's own two minutes, and as long again for it to begin.
    for _ in 0..2 * NOZZLE_HEAT_WAIT.as_secs() {
        if bench.events("resume_restored").await.len() >= count {
            return;
        }
        bench.clock.step(1);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// What the printer received after a slow-down that ran out during a stop
/// was ended, and what the record says of it: 250 C then 100% when the nozzle
/// heats; nothing when the 250 C is refused, both items failed; and the
/// 250 C alone when the nozzle stays at 240 C, the speed failed saying so.
fn what_the_slow_down_ended_in(case: &str, restored: &Value, after: &[HeatOrSpeed]) {
    match case {
        "heats" => {
            assert_eq!(
                after,
                [
                    HeatOrSpeed::Nozzle { target_c: 250.0 },
                    HeatOrSpeed::Speed { percent: 100.0 }
                ]
            );
            assert_eq!(outcomes(restored), vec![json!("sent"), json!("sent")]);
        }
        "refused" => {
            assert!(after.is_empty(), "{after:?}");
            for outcome in outcomes(restored) {
                assert!(outcome["failed"]["reason"].is_string(), "{restored}");
            }
        }
        _ => {
            assert_eq!(after, [HeatOrSpeed::Nozzle { target_c: 250.0 }]);
            assert_eq!(outcomes(restored)[0], json!("sent"));
            assert!(
                outcomes(restored)[1]["failed"]["reason"]
                    .as_str()
                    .is_some_and(|reason| reason.contains("240 C")),
                "{restored}"
            );
        }
    }
}

/// A server restarted during a stop, with a person's speed, flow, nozzle,
/// chamber target and fans set before it, sends none of them after the
/// resume; the check and the record list none of them, and each message says
/// nothing set before the restart was put back and names what to check. A
/// flow set after the restart is put back and listed, and a temporary speed
/// that runs out after the restart still ends once the print moves on.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_during_a_stop_puts_back_only_what_was_set_since() {
    let mut bench = Bench::printing(petg(&[FILE_CHAMBER, FILE_FANS])).await;
    bench.octoprint.has_heated_chamber(true);
    file_starts(&bench, &[FILE_CHAMBER, FILE_FANS]).await;
    // A temporary speed first, so what it puts back as it ends is the print's
    // own rather than the person's.
    let slowed = bench
        .operator(
            "set_feedrate_factor",
            json!({ "factor": 0.7, "duration_s": 60 }),
        )
        .await;
    assert_eq!(decided(&slowed), "accepted", "{slowed}");
    let before = [
        "M220 S80",
        "M221 S95",
        "M104 S255",
        "M141 S30",
        "M106 P3 S204",
    ];
    person_sends(&bench, &before).await;
    let (at, to) = places(&bench);
    stopped(&bench, Route::Octoprint, at).await;
    bench.restart().await;
    person_sends(&bench, &["M221 S97"]).await;
    bench.clock.step(61);
    bench.polled(6).await;
    let checked = check(&bench).await;
    assert_eq!(
        items(&checked["will_restore"]),
        vec![expected("flow", percent(97.0), "operator")]
    );
    let names = |message: &str| {
        ["restarted", "speed", "flow", "nozzle", "chamber", "fans"]
            .iter()
            .all(|word| message.contains(word))
    };
    assert!(checked["message"].as_str().is_some_and(names), "{checked}");
    assert!(bench.events("intervention_expired").await.is_empty());
    carried_on(&bench, Route::Octoprint, at).await;
    let (restored, received) = moved_on(&bench, to).await;
    assert_eq!(
        items(&restored["items"]),
        vec![expected("flow", percent(97.0), "operator")]
    );
    assert!(
        restored["message"].as_str().is_some_and(names),
        "{restored}"
    );
    let expired = bench.until("intervention_expired", 1).await;
    assert_eq!(expired[0]["payload"]["outcome"], "restored", "{expired:?}");
    let after = received_since(&bench, received);
    for line in before {
        assert_eq!(count(&after, line), 0, "{line}: {after:?}");
    }
}

/// A speed or a nozzle target that did not reach the printer is never
/// recorded `sent`. Putting back 60% and 240 C on a file sliced at 250 C, for
/// each of the two in turn, the other going out: refused, the item says
/// `failed`; taken and never shown going out, `not_seen`. Each gives its
/// reason, the printer keeps the value it had for it, the other is `sent`,
/// and the message names the one not seen arriving and says speed and
/// nozzle may not match.
#[tokio::test(flavor = "multi_thread")]
async fn a_speed_or_nozzle_that_did_not_reach_the_printer_is_never_sent() {
    for (blocked, how) in [
        ("speed", "refused"),
        ("speed", "held back"),
        ("nozzle", "refused"),
        ("nozzle", "held back"),
    ] {
        let bench = Bench::printing(Setup::petg()).await;
        person_sends(&bench, &["M220 S60"]).await;
        let (at, to) = places(&bench);
        stopped(&bench, Route::Octoprint, at).await;
        carried_on(&bench, Route::Octoprint, at).await;
        match (blocked, how) {
            ("speed", "refused") => bench.octoprint.refuses_feedrates(true),
            ("nozzle", "refused") => bench.octoprint.refuses_tool_requests(true),
            ("speed", _) => bench.octoprint.holds_back_commands("M220"),
            _ => bench.octoprint.holds_back_commands("M104"),
        }
        let (restored, _) = moved_on(&bench, to).await;
        assert_eq!(
            items(&restored["items"]),
            vec![
                expected("speed", percent(60.0), "operator"),
                expected("nozzle", celsius(240.0), "speed_rule"),
            ]
        );
        let (blocked_at, other_at) = if blocked == "speed" { (0, 1) } else { (1, 0) };
        let outcome = &outcomes(&restored)[blocked_at];
        let word = if how == "refused" {
            "failed"
        } else {
            "not_seen"
        };
        assert!(
            outcome[word]["reason"].is_string(),
            "{blocked} {how}: {restored}"
        );
        assert_eq!(outcomes(&restored)[other_at], json!("sent"));
        let message = restored["message"].as_str().unwrap_or_default();
        assert!(message.contains(&format!("The {blocked} at")), "{message}");
        assert!(message.contains("may not match"), "{message}");
        let holds = Holds::of(&bench.octoprint.printer_received(), &[]);
        if blocked == "speed" {
            assert_eq!(holds.speed, Some(60.0), "the speed it had");
            assert_c(bench.nozzle(), 240.0, "the nozzle the printer holds");
        } else {
            assert_c(bench.nozzle(), FILE_C, "the nozzle it had");
            assert_eq!(holds.speed, Some(60.0));
        }
    }
}

/// A chamber target `OctoPrint` refuses because its printer profile has no
/// heated chamber is recorded `failed` with its words: nothing on its terminal
/// showed it dropped. Its message gives the setting and the whole command to
/// send it again, which works pasted as it stands and records a real reason;
/// a file that sets no input shaping has none sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_chamber_target_says_how_to_send_it_again() {
    let bench = Bench::printing(petg(&[FILE_CHAMBER, FILE_FANS])).await;
    file_starts(&bench, &[FILE_CHAMBER, FILE_FANS]).await;
    let (restored, received, _) = round_trip(&bench, Route::Octoprint).await;
    let target = &restored["items"][0];
    assert_eq!(
        item(target),
        expected("chamber_target", celsius(35.0), "file")
    );
    assert!(
        target["outcome"]["failed"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("does not have a heated chamber")),
        "{target}"
    );
    let message = restored["message"].as_str().unwrap_or_default();
    let command = message
        .split("send the target again with: ")
        .nth(1)
        .and_then(|rest| rest.split(" --reason ").nth(1).map(|reason| (rest, reason)))
        .unwrap_or_else(|| panic!("no command to send it again: {message}"));
    assert!(
        command.0.starts_with(&format!(
            "printobserver restore-chamber --print-id {} --actor operator",
            bench.print_id
        )),
        "{message}"
    );
    let reason = command
        .1
        .split('"')
        .nth(1)
        .unwrap_or_else(|| panic!("a quoted reason: {message}"));
    assert!(!reason.contains("..."), "{message}");
    assert!(message.contains("chamber target"), "{message}");
    assert!(message.contains("turn on \"Heated chamber\""), "{message}");
    let after = received_since(&bench, received);
    assert!(
        after.iter().all(|line| !line.starts_with("M593")),
        "{after:?}"
    );

    // Pasted as it stands, once the setting is on.
    bench.octoprint.has_heated_chamber(true);
    let resent = bench
        .operator("restore_chamber", json!({ "reason": reason }))
        .await;
    assert_eq!(decided(&resent), "accepted", "{resent}");
    assert_eq!(
        resent["record"]["request"]["action"]["reason"],
        json!(reason)
    );
}

/// `check-resume` changes nothing at the printer and answers each case with
/// its own next step — held at the printer's screen, `Pausing` and
/// `Resuming` here, and the rest below — each with how long the print has
/// stood still, what stopped it and who holds it, and after a long stop what
/// to look for. With the heater off each message starts with clearing the
/// heater message.
#[tokio::test(flavor = "multi_thread")]
async fn check_resume_answers_at_the_screen_and_while_pausing() {
    let untouched = |bench: &Bench| {
        (
            bench.octoprint.printer_received(),
            bench.octoprint.job_requests().len(),
            bench.octoprint.tool_target_requests(),
        )
    };
    let clear = "Clear the heater message on the printer's screen";

    // Held at the printer's screen, the heater off.
    let bench = Bench::printing(Setup::petg()).await;
    let (at, _) = places(&bench);
    stopped(&bench, Route::Screen, at).await;
    bench.octoprint.targets(0.0, 85.0);
    bench.octoprint.tools_read(150.0);
    bench.clock.step(11 * 60);
    bench.polled(3).await;
    let before = untouched(&bench);
    let checked = check(&bench).await;
    assert_eq!(untouched(&bench), before, "the check changed the printer");
    assert_eq!(checked["next_step"], "continue_at_printer", "{checked}");
    assert_eq!(checked["held_by"], "printer_screen");
    assert_eq!(checked["stopped_by"], "printer");
    assert!(
        checked["paused_s"]
            .as_i64()
            .is_some_and(|waited| waited >= 600)
    );
    assert!(!checked["look_for"].as_array().expect("a list").is_empty());
    assert!(
        checked["message"]
            .as_str()
            .is_some_and(|message| message.starts_with(clear)),
        "{checked}"
    );
    in_order(
        &checked["message"],
        &[clear, "let the nozzle warm up", "purge", "Continue"],
    );

    // `Pausing`, then `Resuming`.
    let bench = Bench::printing(Setup::petg()).await;
    let (at, _) = places(&bench);
    for state in ["Pausing", "Resuming"] {
        bench.reports(state, at).await;
        let checked = check(&bench).await;
        assert_eq!(checked["next_step"], "wait", "{state}: {checked}");
        assert_eq!(checked["ready"], false);
        assert_eq!(checked["held_by"], "octoprint", "{state}: {checked}");
        // Still pausing, the print stands still under a pause made outside
        // printobserver; once `OctoPrint` is resuming it is carrying on, and
        // stands still no longer.
        if state == "Pausing" {
            assert!(checked["paused_s"].is_i64(), "{state}: {checked}");
            assert_eq!(checked["stopped_by"], "outside", "{state}: {checked}");
        } else {
            assert_eq!(checked["paused_s"], Value::Null, "{state}: {checked}");
        }
    }

    // A print that is not there, and one that has ended, have nothing to
    // resume and are refused.
    let unknown = printobserver_types::PrintId::new();
    assert_eq!(
        bench
            .status_of(&format!("/prints/{unknown}/check_resume"))
            .await,
        reqwest::StatusCode::NOT_FOUND
    );
    bench.at(at).await;
    let cancelled = bench.operator("cancel", json!({})).await;
    assert_eq!(decided(&cancelled), "accepted", "{cancelled}");
    bench.until("print_ended", 1).await;
    assert_eq!(
        bench
            .status_of(&format!("/prints/{}/check_resume", bench.print_id))
            .await,
        reqwest::StatusCode::CONFLICT
    );
}

/// `check-resume` under a pause the firmware holds, with the heater off,
/// says the printer warms its nozzle once the resume is sent and asks for no
/// purge; under one it does not hold, a cold nozzle is `warm_nozzle_first`,
/// in order, and a warm one `resume`. Asking changes nothing at the printer.
#[tokio::test(flavor = "multi_thread")]
async fn check_resume_says_who_warms_a_cold_nozzle() {
    let untouched = |bench: &Bench| {
        (
            bench.octoprint.printer_received(),
            bench.octoprint.job_requests().len(),
            bench.octoprint.tool_target_requests(),
        )
    };
    let clear = "Clear the heater message on the printer's screen";

    // Held by the firmware's own pause, the heater off: the printer warms
    // its nozzle once the resume is sent.
    let bench = Bench::printing(Setup::petg()).await;
    bench.octoprint.pause_scripts(&["M601"], &["M602"]);
    let paused = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");
    bench.octoprint.pushes_logs(&[HOST_PAUSE]);
    let (at, _) = places(&bench);
    stopped(&bench, Route::Octoprint, at).await;
    bench.octoprint.targets(0.0, 85.0);
    bench.octoprint.tools_read(150.0);
    bench.polled(2).await;
    let before = untouched(&bench);
    let checked = check(&bench).await;
    assert_eq!(untouched(&bench), before);
    assert_eq!(checked["next_step"], "resume", "{checked}");
    assert_eq!(checked["ready"], true);
    assert_eq!(checked["held_by"], "firmware");
    assert_eq!(checked["stopped_by"], "operator");
    assert!(checked["paused_s"].is_i64(), "{checked}");
    assert_eq!(checked["nozzle"]["reheats_itself"], true);
    assert_eq!(checked["nozzle"]["heater_off"], true);
    let message = checked["message"].as_str().unwrap_or_default();
    assert!(message.starts_with(clear), "{message}");
    assert!(message.contains("warms its nozzle"), "{message}");
    assert!(!message.contains("purge"), "{message}");

    // Paused without it, cold, the heater on and then off; then warm.
    let bench = Bench::printing(Setup::petg()).await;
    let (at, _) = places(&bench);
    stopped(&bench, Route::Octoprint, at).await;
    bench.octoprint.tools_read(150.0);
    bench.polled(2).await;
    let checked = check(&bench).await;
    assert_eq!(checked["next_step"], "warm_nozzle_first", "{checked}");
    assert_eq!(checked["held_by"], "octoprint");
    assert_eq!(checked["stopped_by"], "outside");
    assert!(checked["paused_s"].is_i64());
    in_order(
        &checked["message"],
        &[
            "look at the printer",
            "clear of the part",
            "warm",
            "purge",
            "ask to resume again",
        ],
    );
    bench.octoprint.targets(0.0, 85.0);
    bench.polled(2).await;
    let checked = check(&bench).await;
    assert_eq!(checked["next_step"], "warm_nozzle_first", "{checked}");
    assert!(
        checked["message"]
            .as_str()
            .is_some_and(|message| message.starts_with(clear)),
        "{checked}"
    );
    in_order(
        &checked["message"],
        &[
            clear,
            "let the nozzle warm up",
            "clear of the part",
            "purge",
        ],
    );
    bench.octoprint.targets(FILE_C, 85.0);
    bench.octoprint.tools_read(FILE_C);
    bench.polled(2).await;
    let checked = check(&bench).await;
    assert_eq!(checked["next_step"], "resume", "{checked}");
    assert_eq!(checked["ready"], true);
    assert_eq!(checked["nozzle"]["ready"], true);
    assert!(checked["look_for"].as_array().expect("a list").is_empty());
}

/// Each of `parts` is in `message`, in this order.
#[track_caller]
fn in_order(message: &Value, parts: &[&str]) {
    let message = message.as_str().unwrap_or_default();
    let mut from = 0;
    for part in parts {
        let at = message[from..]
            .find(part)
            .unwrap_or_else(|| panic!("{part:?} is not after {from} in {message:?}"));
        from += at + part.len();
    }
}

/// `check-resume` judges the chamber against its standing target and never
/// holds a resume back for it: at 39 C over a 35 C target it is ready, at
/// 40 C not, naming both figures; a target `OctoPrint` dropped alike; with no
/// reading from the last minute its actual is `null` and it is not called
/// hot. Each time the approved resume is sent.
#[tokio::test(flavor = "multi_thread")]
async fn the_chamber_is_judged_and_never_holds_a_resume_back() {
    for heated in [true, false] {
        for (reading, ready) in [(Some(39.0), true), (Some(40.0), false), (None, true)] {
            let bench = Bench::printing(petg(&[FILE_CHAMBER])).await;
            bench.octoprint.has_heated_chamber(heated);
            file_starts(&bench, &[FILE_CHAMBER]).await;
            let (at, _) = places(&bench);
            stopped(&bench, Route::Octoprint, at).await;
            if let Some(chamber_c) = reading {
                bench
                    .octoprint
                    .pushes_logs(&[&temperatures(chamber_c, 36.0)]);
                bench.polled(2).await;
            }
            let checked = check(&bench).await;
            let chamber = &checked["chamber"];
            assert_eq!(chamber["actual_c"], json!(reading), "{checked}");
            assert_eq!(chamber["target_c"], json!(35.0), "{checked}");
            assert_eq!(chamber["ready"], json!(ready), "{checked}");
            let message = checked["message"].as_str().unwrap_or_default();
            if ready {
                assert!(!message.contains("chamber reads"), "{message}");
            } else {
                assert!(
                    message.contains("40 C") && message.contains("35 C"),
                    "{message}"
                );
                assert!(
                    checked["reasons"].as_array().expect("reasons").contains(
                        &json!({ "chamber_hot": { "actual_c": 40.0, "target_c": 35.0 } })
                    ),
                    "{checked}"
                );
            }
            assert_eq!(checked["next_step"], "resume");
            let resumed = bench
                .operator("resume", json!({ "user_approved": true }))
                .await;
            assert_eq!(decided(&resumed), "accepted", "{resumed}");
            assert!(
                bench
                    .octoprint
                    .job_requests()
                    .iter()
                    .any(|request| request["action"] == "resume")
            );
        }
    }
}

/// A cold nozzle under a pause the firmware does not hold — or one where that
/// is not known: no `M601` seen, no answer, or no `M602` in the resume script
/// — has an operator's approved resume refused `nozzle_not_ready`, the
/// printer reporting its nozzle target at 0 C included: neither heat nor a
/// resume reaches `OctoPrint`, the print stays paused, and the message says
/// why and what to do, in order. Once a person warms the nozzle, the same
/// request resumes. The agent's resume is refused as ever.
#[tokio::test(flavor = "multi_thread")]
async fn a_cold_nozzle_under_a_pause_not_known_to_be_the_firmwares_is_refused() {
    for (after_paused, answers, before_resumed) in [
        (&[][..], false, &["M602"][..]),
        (&["M601"][..], false, &["M602"][..]),
        (&["M601"][..], true, &[][..]),
    ] {
        let bench = Bench::printing(Setup::petg()).await;
        bench.octoprint.pause_scripts(after_paused, before_resumed);
        let paused = bench.operator("pause", json!({})).await;
        assert_eq!(decided(&paused), "accepted", "{paused}");
        if answers {
            bench.octoprint.pushes_logs(&[HOST_PAUSE]);
        }
        let (at, _) = places(&bench);
        stopped(&bench, Route::Octoprint, at).await;
        for target_c in [FILE_C, 0.0] {
            bench.octoprint.targets(target_c, 85.0);
            bench.octoprint.tools_read(150.0);
            bench.polled(2).await;
            let requests = (
                bench.octoprint.job_requests().len(),
                bench.octoprint.tool_target_requests(),
            );
            let refused = bench
                .operator("resume", json!({ "user_approved": true }))
                .await;
            assert_eq!(decided(&refused), "nozzle_not_ready", "{refused}");
            let reason = &refused["record"]["decision"]["rejected"]["nozzle_not_ready"];
            in_order(
                &reason["message"],
                &[
                    "look at the printer",
                    "clear of the part",
                    "warm",
                    "purge",
                    "ask to resume again",
                ],
            );
            assert_eq!(
                (
                    bench.octoprint.job_requests().len(),
                    bench.octoprint.tool_target_requests(),
                ),
                requests,
                "something reached OctoPrint"
            );
        }
        let agents = bench
            .agent("resume", json!({ "user_approved": true }))
            .await;
        assert_ne!(decided(&agents), "accepted", "{agents}");
        bench.octoprint.targets(FILE_C, 85.0);
        bench.octoprint.tools_read(FILE_C);
        bench.polled(2).await;
        let resumed = bench
            .operator("resume", json!({ "user_approved": true }))
            .await;
        assert_eq!(decided(&resumed), "accepted", "{resumed}");
    }
}

/// A PETG print paused at 250 C, under a pause the firmware does not hold, to
/// be put back to 60% and 240 C, is ready with its nozzle at 250 C, and is put
/// back to 60% and 240 C; 5 C below the 240 C it is ready too, and 6 C below
/// it is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_hotter_nozzle_is_never_refused_as_cold() {
    let bench = Bench::printing(Setup::petg()).await;
    person_sends(&bench, &["M220 S60"]).await;
    let (restored, _, answer) = round_trip(&bench, Route::Printobserver).await;
    let answer = answer.expect("printobserver resumed it");
    assert_eq!(
        answer["resume"]["nozzle"]["actual_c"],
        json!(FILE_C),
        "{answer}"
    );
    assert_eq!(
        answer["resume"]["nozzle"]["target_c"],
        json!(240.0),
        "{answer}"
    );
    assert_eq!(
        items(&restored["items"]),
        vec![
            expected("speed", percent(60.0), "operator"),
            expected("nozzle", celsius(240.0), "speed_rule"),
        ]
    );
    assert_c(bench.nozzle(), 240.0, "the nozzle the printer holds");
    for (reads, decision) in [(235.0, "accepted"), (234.0, "nozzle_not_ready")] {
        let (at, _) = (bench.gcode.in_layer(14), bench.gcode.in_layer(15));
        stopped(&bench, Route::Octoprint, at).await;
        bench.octoprint.tools_read(reads);
        bench.polled(2).await;
        let resumed = bench
            .operator("resume", json!({ "user_approved": true }))
            .await;
        assert_eq!(decided(&resumed), decision, "{reads}: {resumed}");
        if decision == "accepted" {
            bench.reports("Printing", at).await;
            bench.octoprint.tools_read(240.0);
            moved_on(&bench, bench.gcode.in_layer(15)).await;
        }
    }
}

/// A resume at the printer's screen is followed by the putting back, and its
/// record says what was not at its target as the print moved on, by what each
/// read after it did: a cold
/// nozzle, the chamber 5 C over its target — a target `OctoPrint` dropped
/// included — each with both figures; with both at their targets that
/// neither was off; with no chamber reading, that the chamber was not known.
#[tokio::test(flavor = "multi_thread")]
async fn a_continue_at_the_screen_says_what_was_not_at_its_target() {
    for (heated, nozzle_c, chamber_c, said) in [
        (
            true,
            150.0,
            Some(35.0),
            "the nozzle read 150 C against its 250 C target",
        ),
        (
            true,
            FILE_C,
            Some(40.0),
            "the chamber read 40 C against its 35 C target",
        ),
        (
            false,
            FILE_C,
            Some(40.0),
            "the chamber read 40 C against its 35 C target",
        ),
        (
            true,
            FILE_C,
            Some(35.0),
            "neither the nozzle nor the chamber was off its target",
        ),
        (true, FILE_C, None, "the chamber was not known"),
    ] {
        let bench = Bench::printing(petg(&[FILE_CHAMBER])).await;
        bench.octoprint.has_heated_chamber(heated);
        file_starts(&bench, &[FILE_CHAMBER]).await;
        let (at, to) = places(&bench);
        stopped(&bench, Route::Screen, at).await;
        carried_on(&bench, Route::Screen, at).await;
        bench.octoprint.tools_read(nozzle_c);
        // What it read while the print stood still is not how it moved on.
        if chamber_c.is_some() {
            bench.octoprint.pushes_logs(&[&temperatures(30.0, 36.0)]);
        }
        bench.polled(2).await;
        bench.at(to).await;
        if let Some(chamber_c) = chamber_c {
            bench
                .octoprint
                .pushes_logs(&[&temperatures(chamber_c, 36.0)]);
        }
        let restored = bench.until("resume_restored", 1).await[0]["payload"].clone();
        let message = restored["message"].as_str().unwrap_or_default();
        assert!(message.contains(said), "{said}: {message}");
        assert!(message.contains("chamber target at 35 C"), "{message}");
    }
}

/// With the recorded lines of a stall and of the person's Continue as the
/// scripted printer's output, what the person set before the stall is put back
/// once, after the print moves on.
#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_stall_and_continue_put_back_what_the_person_set() {
    let bench = Bench::printing(Setup::petg()).await;
    person_sends(&bench, &["M221 S95"]).await;
    let (at, to) = places(&bench);
    bench.at(at).await;
    bench.octoprint.pushes_logs(&RECORDED_STALL);
    bench.until("printer_stop_reached", 1).await;
    let stood = bench.octoprint.printer_received().len();
    bench.octoprint.pushes_logs(&RECORDED_CONTINUE);
    bench.at(at).await;
    assert_eq!(bench.octoprint.printer_received().len(), stood);
    let (restored, received) = moved_on(&bench, to).await;
    assert_eq!(
        items(&restored["items"]),
        vec![expected("flow", percent(95.0), "operator")]
    );
    assert_eq!(count(&received_since(&bench, received), "M221 S95"), 1);
}

/// One whole recovery, with a setting to put back: the stall, the heater going
/// off, an approved resume refused `continue_at_printer`, Continue, the
/// queued pause the firmware then holds, its heater going off again, and an
/// approved resume. One resume is sent and no heat, its answer giving the
/// nozzle's temperature and saying that the printer warms it first; the
/// stand-in firmware reheats to its own target before its first move; the
/// stop ends once the job moves on; and only then is the setting sent, once,
/// with one `print_resumed`, the operator's, and one `resume_restored`. Ended
/// at the screen with no queued pause, it is put back once too.
#[tokio::test(flavor = "multi_thread")]
async fn a_whole_recovery_puts_back_once_after_the_print_moves_on() {
    use crate::printer_stopping::{Bench as Stopping, approved, decided, stall_position};
    use crate::stalling_firmware::{COOLED_C, Phase};

    for queued in [true, false] {
        let bench = Stopping::printing(Duration::from_secs(24 * 60 * 60)).await;
        bench.octoprint.pause_scripts(&["M601"], &["M602"]);
        bench.sent_by_a_client("M221 S95");
        bench.polled(2).await;
        let at = stall_position(&bench);
        bench.at(at);
        if queued {
            let paused = bench.operator("pause", json!({})).await;
            assert_eq!(decided(&paused), "accepted", "{paused}");
            bench.firmware_takes().await;
        }
        bench.stalls_at(at).await;
        bench.heater_times_out().await;
        let refused = bench.operator("resume", approved()).await;
        assert_eq!(decided(&refused), "continue_at_printer", "{refused}");
        bench.continue_pressed().await;
        bench.warms_up("printer_screen").await;
        if queued {
            assert_eq!(bench.firmware().phase, Phase::Paused);
            bench.octoprint.pushes_logs(&[HOST_PAUSE]);
            bench.polled(3).await;
            bench.heater_times_out().await;
            let resumed = bench.operator("resume", approved()).await;
            assert_eq!(decided(&resumed), "accepted", "{resumed}");
            let check = &resumed["resume"];
            assert_eq!(check["nozzle"]["actual_c"], json!(COOLED_C), "{resumed}");
            assert_eq!(check["nozzle"]["reheats_itself"], true, "{resumed}");
            assert!(
                check["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("warms its nozzle")),
                "{resumed}"
            );
            assert_eq!(
                bench.pauses_and_resumes(),
                vec!["pause".to_owned(), "resume".to_owned()]
            );
            bench.firmware_takes().await;
            bench.warms_up("printer_screen").await;
        }
        assert_eq!(bench.octoprint.tool_target_requests(), 0, "heat was sent");
        assert_eq!(
            bench.position(),
            at,
            "the job moved while the nozzle warmed"
        );
        let stood = bench.octoprint.printer_received().len();
        assert_eq!(count(&bench.octoprint.printer_received(), "M221 S95"), 1);
        bench.firmware_steps().await;
        bench.until("printer_stop_ended", 1).await;
        bench.firmware_steps().await;
        let restored = bench.until("resume_restored", 1).await;
        assert_eq!(restored.len(), 1);
        let restored = &restored[0]["payload"];
        assert_eq!(
            items(&restored["items"]),
            vec![expected("flow", percent(95.0), "operator")],
            "{restored}"
        );
        assert_eq!(outcomes(restored), vec![json!("sent")]);
        let after = bench.octoprint.printer_received()[stood..].to_vec();
        assert_eq!(count(&after, "M221 S95"), 1, "{after:?}");
        let resumed = bench.events("print_resumed").await;
        assert_eq!(resumed.len(), 1, "{resumed:?}");
        assert_eq!(resumed[0]["payload"]["resumed_by"], "operator");
        assert_eq!(restored["resumed_event_id"], resumed[0]["id"]);
        let firmware = bench.firmware();
        assert_eq!(firmware.moves_below_target(), Vec::new());
        assert!(!firmware.moves.is_empty(), "the firmware never moved");
    }
}

/// Synthetic: the file's own flow.
const FILE_FLOW: &str = "M221 S100";

/// Where the printer's own pause leaves the job as it is resumed: the end of the
/// one line of the file `OctoPrint` sends straight after the resume.
const FIRST_ADVANCE: i64 = 11;

/// How far the two minutes the printer heats for are stepped at a time, in
/// seconds, and how often.
const HEATING_STEPS: (i64, usize) = (15, 8);

/// A print whose file sets the chamber's target, its fans and the flow, of an
/// `OctoPrint` whose pause sends the printer's own pause and whose resume sends
/// the printer's own resume, paused through printobserver and standing still
/// with its nozzle reading `nozzle_c` and its chamber 30 C.
async fn held_by_the_printers_own_pause(nozzle_c: f64) -> Bench {
    let bench = Bench::printing(petg(&[FILE_CHAMBER, FILE_FANS, FILE_FLOW])).await;
    bench.octoprint.has_heated_chamber(true);
    bench.octoprint.pause_scripts(&["M601"], &["M602"]);
    file_starts(&bench, &[FILE_CHAMBER, FILE_FANS, FILE_FLOW]).await;
    let paused = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");
    bench.octoprint.pushes_logs(&[HOST_PAUSE]);
    let (at, _) = places(&bench);
    stopped(&bench, Route::Octoprint, at).await;
    bench.octoprint.tools_read(nozzle_c);
    bench.octoprint.pushes_logs(&[&temperatures(30.0, 36.0)]);
    bench.polled(2).await;
    bench
}

/// The printer takes its own resume and one line of the file, and then nothing
/// for two minutes while it heats: every command sent to it now queues, and
/// nothing is put back.
async fn the_printer_heats_for_two_minutes(bench: &Bench, at: i64) {
    bench.reports("Printing", at).await;
    bench.octoprint.sends_from_file(&[FIRST_FILE_LINE]);
    for held_back in ["M141", "M106", "M221"] {
        bench.octoprint.holds_back_commands(held_back);
    }
    bench.at(at + FIRST_ADVANCE).await;
    let received = bench.octoprint.printer_received().len();
    let requested = bench.octoprint.requests().len();
    let (step, times) = HEATING_STEPS;
    for _ in 0..times {
        bench.clock.step(step);
        bench.octoprint.pushes_logs(&[&temperatures(31.0, 36.0)]);
        bench.polled(2).await;
    }
    assert_eq!(
        bench.octoprint.printer_received().len(),
        received,
        "something was put back while the printer heated"
    );
    let asked: Vec<String> = bench.octoprint.requests()[requested..]
        .iter()
        .filter(|request| request.starts_with("POST") && !request.contains("login"))
        .cloned()
        .collect();
    assert_eq!(
        asked,
        Vec::<String>::new(),
        "asked while the printer heated"
    );
    assert!(
        bench.events("resume_restored").await.is_empty(),
        "recorded while the printer heated"
    );
}

/// One of a record's instants, when it carries it.
fn instant(value: &Value) -> Option<Timestamp> {
    (!value.is_null())
        .then(|| printobserver_types::serde_json::from_value(value.clone()).expect("an instant"))
}

/// After the printer's own pause it answers the resume at once, takes one line
/// of the file and then nothing for two minutes while it heats up and moves back
/// over the print, and only then says it is printing again. Nothing is put back
/// until it says so; then the chamber's target, its fans and the flow each go
/// out and are recorded `sent`. The nozzle and the chamber recorded are what
/// each read after that, never before, and so is `moved_on_at`;
/// `nozzle_ready_at` is when the nozzle was first read ready after the resume,
/// which a nozzle still hot is long before the printer carries on. It is one
/// resume, through printobserver.
#[tokio::test(flavor = "multi_thread")]
async fn what_a_resume_puts_back_goes_out_once_the_printer_carries_on() {
    for hot in [false, true] {
        let stands_at = if hot { FILE_C } else { 150.0 };
        let bench = Box::pin(held_by_the_printers_own_pause(stands_at)).await;
        let (at, to) = places(&bench);
        let answer = bench
            .operator("resume", json!({ "user_approved": true }))
            .await;
        assert_eq!(decided(&answer), "accepted", "hot {hot}: {answer}");
        let resumed_by = bench.clock.now();
        the_printer_heats_for_two_minutes(&bench, at).await;

        let warmed = bench.clock.now();
        bench.octoprint.tools_read(249.0);
        bench.clock.step(5);
        bench.polled(2).await;
        bench.octoprint.sends_every_command();
        bench.octoprint.tools_read(248.0);
        let carried_on_at = bench.clock.now();
        bench.octoprint.pushes_logs(&[HOST_RESUME]);
        bench.at(to).await;
        bench.octoprint.pushes_logs(&[&temperatures(36.0, 36.0)]);

        let restored = bench.until("resume_restored", 1).await[0]["payload"].clone();
        assert_eq!(
            items(&restored["items"]),
            vec![
                expected("chamber_target", celsius(35.0), "file"),
                expected("chamber_fans", json!("automatic"), "file"),
                expected("flow", percent(100.0), "file"),
            ],
            "{restored}"
        );
        assert_eq!(outcomes(&restored), vec![json!("sent"); 3], "{restored}");
        let message = restored["message"].as_str().unwrap_or_default();
        assert!(!message.contains("Heated chamber"), "{message}");
        assert_eq!(restored["nozzle"]["actual_c"], json!(248.0), "{restored}");
        assert_eq!(restored["chamber"]["actual_c"], json!(36.0), "{restored}");
        let moved = instant(&restored["moved_on_at"]).expect("it moved on");
        assert!(moved >= carried_on_at, "{moved} before {carried_on_at}");
        let ready = instant(&restored["nozzle_ready_at"]).expect("it was read ready");
        if hot {
            assert!(ready >= resumed_by && ready < warmed, "{ready}");
        } else {
            assert!(ready >= warmed && ready < carried_on_at, "{ready}");
        }
        let resumed = bench.events("print_resumed").await;
        assert_eq!(resumed.len(), 1, "{resumed:#?}");
        assert_eq!(resumed[0]["payload"]["route"], "printobserver");
        assert!(bench.events("print_paused").await.is_empty());
    }
}

/// With the terminal unreadable — from before the pause, or lost while the
/// printer heats — nothing shows the printer carrying on or a command going
/// out. The print then counts as moving when its file position advances a second
/// time, its first advance being the one line sent straight after the resume:
/// `moved_on_at` and the nozzle's reading are from then, the chamber, which only
/// the terminal gives, is not known rather than what it read before, and every
/// setting is `not_seen`, none of them `sent` or `dropped`.
#[tokio::test(flavor = "multi_thread")]
async fn with_no_terminal_the_second_advance_is_the_print_moving() {
    for lost_heating in [false, true] {
        let bench = Box::pin(held_by_the_printers_own_pause(FILE_C)).await;
        let (at, to) = places(&bench);
        let loses_the_terminal = async || {
            bench.octoprint.refuses_sockets(true);
            bench.octoprint.drops_sockets();
            bench.polled(3).await;
        };
        if !lost_heating {
            loses_the_terminal().await;
        }
        carried_on(&bench, Route::Printobserver, at).await;
        if lost_heating {
            bench.at(at + FIRST_ADVANCE).await;
            loses_the_terminal().await;
        }
        the_printer_heats_for_two_minutes(&bench, at).await;

        bench.octoprint.sends_every_command();
        bench.octoprint.tools_read(248.0);
        let advances_again = bench.clock.now();
        bench.at(to).await;
        let restored = bench.until("resume_restored", 1).await[0]["payload"].clone();
        assert_eq!(items(&restored["items"]).len(), 3, "{restored}");
        for outcome in outcomes(&restored) {
            let reason = outcome["not_seen"]["reason"].as_str().unwrap_or_default();
            assert!(reason.contains("could not be read"), "{restored}");
        }
        let message = restored["message"].as_str().unwrap_or_default();
        assert!(!message.contains("Heated chamber"), "{message}");
        assert!(!message.contains("did not reach"), "{message}");
        assert_eq!(restored["nozzle"]["actual_c"], json!(248.0), "{restored}");
        assert_eq!(restored["chamber"]["actual_c"], Value::Null, "{restored}");
        let moved = instant(&restored["moved_on_at"]).expect("it moved on");
        assert!(moved >= advances_again, "{moved} before {advances_again}");
        assert_eq!(bench.events("print_resumed").await.len(), 1);
    }
}

/// A timed change that runs out while the printer heats after a resume sends
/// nothing until the print carries on, and is ended then: the flow goes back to
/// the file's own, once, with one `resume_restored`.
#[tokio::test(flavor = "multi_thread")]
async fn a_timed_change_that_runs_out_while_the_printer_heats_ends_as_it_carries_on() {
    let bench = Bench::printing(petg(&[FILE_FLOW])).await;
    bench.octoprint.pause_scripts(&["M601"], &["M602"]);
    file_starts(&bench, &[FILE_FLOW]).await;
    let thinner = bench
        .operator(
            "set_flowrate_factor",
            json!({ "factor": 0.95, "duration_s": 60 }),
        )
        .await;
    assert_eq!(decided(&thinner), "accepted", "{thinner}");
    let (at, to) = places(&bench);
    let paused = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");
    bench.octoprint.pushes_logs(&[HOST_PAUSE]);
    stopped(&bench, Route::Octoprint, at).await;
    carried_on(&bench, Route::Printobserver, at).await;
    assert!(bench.events("intervention_expired").await.is_empty());
    // Two minutes: the change runs out in the first.
    the_printer_heats_for_two_minutes(&bench, at).await;
    assert!(
        bench.events("intervention_expired").await.is_empty(),
        "ended before the print carried on"
    );

    bench.octoprint.sends_every_command();
    let received = bench.octoprint.printer_received().len();
    bench.octoprint.pushes_logs(&[HOST_RESUME]);
    bench.at(to).await;
    let restored = bench.until("resume_restored", 1).await[0]["payload"].clone();
    assert_eq!(
        items(&restored["items"]),
        vec![expected("flow", percent(100.0), "file")],
        "{restored}"
    );
    assert_eq!(outcomes(&restored), vec![json!("sent")]);
    let expired = bench.until("intervention_expired", 1).await;
    assert_eq!(expired.len(), 1, "{expired:?}");
    assert_eq!(expired[0]["payload"]["outcome"], "restored", "{expired:?}");
    bench.polled(4).await;
    assert_eq!(count(&received_since(&bench, received), FILE_FLOW), 1);
    assert_eq!(bench.events("resume_restored").await.len(), 1);
}

/// Grant the agent and the supervisor what a resume the detector earned takes.
fn grant_the_resume(document: &mut toml::Value) {
    let words = |kinds: &[&str]| {
        toml::Value::Array(
            kinds
                .iter()
                .map(|kind| toml::Value::String((*kind).to_owned()))
                .collect(),
        )
    };
    set(
        document,
        "safety.actions.system",
        words(&[
            "resume",
            "set_feedrate_factor",
            "set_flowrate_factor",
            "set_tool_target_c",
            "set_fan_percent",
        ]),
    );
}

/// A resume still waited for holds up no other resume: the detector pauses the
/// print again and the agent, its turn still open, corrects it, and the resume
/// that earns is sent while the first resume's putting back still waits — for a
/// printer heating up to carry on, and for a nozzle to heat before a faster
/// speed.
#[tokio::test(flavor = "multi_thread")]
async fn a_resume_the_detector_earned_is_sent_while_another_still_waits() {
    for waits_for in ["the printer", "the nozzle"] {
        let bench = Bench::printing(Setup {
            edit: grant_the_resume,
            ..Setup::petg()
        })
        .await;
        let (at, to) = places(&bench);
        if waits_for == "the printer" {
            bench.octoprint.pause_scripts(&["M601"], &["M602"]);
            person_sends(&bench, &["M221 S95"]).await;
            let paused = bench.operator("pause", json!({})).await;
            assert_eq!(decided(&paused), "accepted", "{paused}");
            bench.octoprint.pushes_logs(&[HOST_PAUSE]);
            stopped(&bench, Route::Octoprint, at).await;
            carried_on(&bench, Route::Printobserver, at).await;
            the_printer_heats_for_two_minutes(&bench, at).await;
        } else {
            // A person's slow-down and cooler nozzle that ran out while the
            // print stood: the nozzle goes up first, and stays cold.
            for (action, fields) in [
                (
                    "set_feedrate_factor",
                    json!({ "factor": 0.8, "duration_s": 60 }),
                ),
                (
                    "set_tool_target_c",
                    json!({ "tool": 0, "target_c": 240.0, "duration_s": 60 }),
                ),
            ] {
                let set = bench.operator(action, fields).await;
                assert_eq!(decided(&set), "accepted", "{set}");
            }
            bench.octoprint.tools_read(240.0);
            stopped(&bench, Route::Octoprint, at).await;
            bench.clock.step(61);
            bench.polled(6).await;
            carried_on(&bench, Route::Printobserver, at).await;
            let sent = bench.octoprint.heat_and_speed().len();
            bench.at(to).await;
            let sent = heat_and_speed_reach(&bench, sent + 1).await;
            assert_eq!(sent.last(), Some(&HeatOrSpeed::Nozzle { target_c: FILE_C }));
        }
        let resumes = |bench: &Bench| {
            bench
                .octoprint
                .job_requests()
                .iter()
                .filter(|request| request["action"] == "resume")
                .count()
        };
        assert_eq!(resumes(&bench), 1);

        bench.reports("Paused", bench.gcode.in_layer(13)).await;
        bench.detector_paused().await;
        let corrected = bench
            .agent(
                "set_fan_percent",
                json!({ "percent": 40.0, "duration_s": 600 }),
            )
            .await;
        assert_eq!(decided(&corrected), "accepted", "{corrected}");
        bench.clock.step(GRACE_S);
        until("the resume the detector earned", || resumes(&bench) == 2).await;
        assert!(
            bench.events("resume_restored").await.is_empty(),
            "{waits_for}: the first resume was no longer waiting"
        );
    }
}

/// The operator keeps the speed while a putting back waits for the nozzle to
/// heat before it: the hold is answered during the wait, with the speed about
/// to be put back, and that speed is what the printer is then sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_speed_kept_while_the_nozzle_heats_is_kept_at_what_is_put_back() {
    let bench = Bench::printing(Setup::petg()).await;
    for (action, fields) in [
        (
            "set_feedrate_factor",
            json!({ "factor": 0.8, "duration_s": 60 }),
        ),
        (
            "set_tool_target_c",
            json!({ "tool": 0, "target_c": 240.0, "duration_s": 60 }),
        ),
    ] {
        let set = bench.operator(action, fields).await;
        assert_eq!(decided(&set), "accepted", "{set}");
    }
    bench.octoprint.tools_read(240.0);
    let (at, to) = places(&bench);
    stopped(&bench, Route::Octoprint, at).await;
    bench.clock.step(61);
    bench.polled(6).await;
    carried_on(&bench, Route::Printobserver, at).await;
    let sent = bench.octoprint.heat_and_speed().len();
    bench.at(to).await;
    heat_and_speed_reach(&bench, sent + 1).await;

    let kept = bench.hold("feedrate", true).await;
    assert_eq!(kept["value"], json!({ "percent": 100.0 }), "{kept}");
    assert!(bench.events("resume_restored").await.is_empty());

    bench.octoprint.tools_read(FILE_C);
    let restored = bench.until("resume_restored", 1).await;
    assert!(
        items(&restored[0]["payload"]["items"]).contains(&expected(
            "speed",
            percent(100.0),
            "file"
        )),
        "{restored:?}"
    );
    assert_eq!(
        bench.context().await["held_settings"][0]["value"],
        json!({ "percent": 100.0 })
    );
}

/// A change that runs out over a second stop, while the first resume's putting
/// back still waits for the nozzle to heat, is left by that putting back as it
/// ends and is ended by the second resume's, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_runs_out_over_a_second_stop_ends_after_that_stops_resume() {
    let bench = Bench::printing(petg(&[FILE_FLOW])).await;
    file_starts(&bench, &[FILE_FLOW]).await;
    for (action, fields) in [
        (
            "set_feedrate_factor",
            json!({ "factor": 0.8, "duration_s": 60 }),
        ),
        (
            "set_tool_target_c",
            json!({ "tool": 0, "target_c": 240.0, "duration_s": 60 }),
        ),
        (
            "set_flowrate_factor",
            json!({ "factor": 0.95, "duration_s": 90 }),
        ),
    ] {
        let set = bench.operator(action, fields).await;
        assert_eq!(decided(&set), "accepted", "{set}");
    }
    bench.octoprint.tools_read(240.0);
    let (at, to) = places(&bench);
    stopped(&bench, Route::Octoprint, at).await;
    bench.clock.step(61);
    bench.polled(6).await;
    carried_on(&bench, Route::Printobserver, at).await;
    let sent = bench.octoprint.heat_and_speed().len();
    bench.at(to).await;
    heat_and_speed_reach(&bench, sent + 1).await;

    // Stopped again with the nozzle still cold, and the flow runs out.
    stopped(&bench, Route::Octoprint, to).await;
    bench.clock.step(30);
    bench.polled(6).await;
    assert!(bench.events("resume_restored").await.is_empty());
    bench.octoprint.tools_read(FILE_C);
    bench.until("resume_restored", 1).await;
    bench.polled(4).await;
    let ended = |events: Vec<Value>| {
        events
            .iter()
            .filter(|event| event["payload"]["adjustable"] == "flowrate")
            .count()
    };
    assert_eq!(ended(bench.events("intervention_expired").await), 0);

    let received = bench.octoprint.printer_received().len();
    carried_on(&bench, Route::Octoprint, to).await;
    let (restored, _) = moved_on(&bench, to + FIRST_ADVANCE).await;
    assert!(
        items(&restored["items"]).contains(&expected("flow", percent(100.0), "file")),
        "{restored}"
    );
    bench.polled(4).await;
    assert_eq!(ended(bench.events("intervention_expired").await), 1);
    assert_eq!(count(&received_since(&bench, received), FILE_FLOW), 1);
}

/// A command `OctoPrint`'s terminal showed it dropping is `dropped`, with the
/// words it gave, and one it showed neither going out nor dropped is `not_seen`.
/// Only a chamber target `OctoPrint` itself says it dropped for want of a heated
/// chamber brings the advice to turn that setting on: dropped for another
/// reason, or not seen, it does not.
#[tokio::test(flavor = "multi_thread")]
async fn each_command_is_recorded_as_the_terminal_showed_it() {
    const NO_CHAMBER: &str = "printer profile has no heated chamber";
    for (why, outcome, advised) in [
        (Some(NO_CHAMBER), "dropped", true),
        (Some("a plugin suppressed it"), "dropped", false),
        (None, "not_seen", false),
    ] {
        let bench = Bench::printing(petg(&[FILE_CHAMBER, FILE_FANS])).await;
        bench.octoprint.has_heated_chamber(true);
        file_starts(&bench, &[FILE_CHAMBER, FILE_FANS]).await;
        person_sends(&bench, &["M221 S95"]).await;
        let (at, to) = places(&bench);
        stopped(&bench, Route::Octoprint, at).await;
        carried_on(&bench, Route::Octoprint, at).await;
        match why {
            Some(why) => bench.octoprint.drops_commands("M141", why),
            None => bench.octoprint.holds_back_commands("M141"),
        }
        let (restored, _) = moved_on(&bench, to).await;
        let target = &outcomes(&restored)[0];
        let reason = target[outcome]["reason"].as_str().unwrap_or_default();
        assert!(reason.contains(why.unwrap_or("neither")), "{restored}");
        assert_eq!(
            outcomes(&restored)[1..],
            [json!("sent"), json!("sent")],
            "{restored}"
        );
        let message = restored["message"].as_str().unwrap_or_default();
        assert_eq!(message.contains("Heated chamber"), advised, "{message}");
        assert!(message.contains("restore-chamber"), "{message}");
        assert_eq!(
            message.contains("did not reach the printer"),
            why.is_some(),
            "{message}"
        );
    }
}
