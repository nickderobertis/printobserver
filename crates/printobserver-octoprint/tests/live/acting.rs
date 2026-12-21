//! Every action the printer port declares, against a real printer.
//!
//! The walk is over the port's own action methods, and each is confirmed at an
//! observable that action actually has. Six of them — start, pause, resume,
//! cancel, tool target and bed target — are confirmed by a snapshot read back
//! afterwards. Three of them are not, and that narrowing is deliberate:
//! `OctoPrint` reports neither an applied feedrate factor nor an applied
//! flowrate factor nor a fan setting, and its setting endpoints answer with no
//! content, so there is no read-back to have. Those three are confirmed instead
//! by what the instance received, through a proxy that records every request and
//! then forwards it to the real instance — which then rules on it, so a request
//! `OctoPrint` would have refused cannot pass here.
//!
//! The expected side of the two factor pins is a literal written into this file
//! rather than something derived from the conversion under test. That is the
//! whole point of pinning them here: a conversion wrong in the same way in both
//! directions round-trips perfectly through this port while commanding the wrong
//! physical factor, and only a number written down independently catches it.

use std::time::Duration;

use printobserver_octoprint::{COMMAND_SET, FAN_PWM_PARAMETER};
use printobserver_printer_api::{Adjustable, ChamberFanMode, PrinterState};
use printobserver_printer_api::{PrinterError, PrinterPort};
use printobserver_types::FileName;

use crate::block_on::block_on;
use crate::env::Scripted;
use crate::proxy::Proxy;
use crate::raw;
use crate::received::Recorded;
use crate::wait;

/// The file the scripted environment uploads and this walk starts.
const HOLD_FILE: &str = "hold.gcode";

/// How long an action has to reach a machine that dwells ten seconds at a time.
const REACHED: Duration = Duration::from_secs(90);

/// The hold print is running, whatever state this environment was left in.
///
/// This runs at both ends of the tier, and each end is for a different reader.
/// At the start it is for this tier: `just octoprint-up` starts a print and
/// answers only once it is running, but this tier cancels and restarts prints,
/// so a second run against one environment finds it where the first left it.
/// At the end it is for the *other* tier on the same machine — `octoprint-env`
/// asserts the print the bring-up recipe started is there to be acted on, and
/// `just test-integration` runs both against the one instance, so a walk that
/// cancelled the print and stopped there would leave that assertion false.
///
/// It waits on `OctoPrint`'s own word rather than on this port's, and that is
/// the point of reading `/api/job` directly here: this port reads `Starting` as
/// `Printing`, deliberately, while the assertion on the other side of the shared
/// machine reads `OctoPrint`'s own state text. Waiting for the port's answer
/// would hand that assertion a window in which the two disagree.
///
/// # Panics
///
/// Panics when the print cannot be started, or when the instance does not say it
/// is printing.
pub fn hold_the_print_running(instance: &Scripted) {
    let printer = instance.printer();
    let state = block_on(printer.job()).expect("a job snapshot").state;
    if state != PrinterState::Printing {
        if state == PrinterState::Paused {
            // `start` on a paused job is a conflict, so clear it first.
            block_on(printer.cancel()).expect("the paused print is cancelled");
            wait_for_job(
                instance,
                &PrinterState::Operational,
                "the paused print to be cancelled",
            );
        }
        block_on(printer.start(FileName::new(HOLD_FILE).expect("a file name")))
            .expect("the hold print starts");
    }
    wait::until(
        "OctoPrint's own job state to say the hold print is printing",
        REACHED,
        || {
            let reported = raw::get(instance, "/api/job")["state"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if reported.starts_with("Printing") {
                Ok(())
            } else {
                Err(format!("`{reported}`"))
            }
        },
    );
}

/// Every action method the printer port declares, against a real printer.
///
/// # Panics
///
/// Panics when an action is not confirmed at its own observable.
pub fn walk(instance: &Scripted) {
    let proxy = Proxy::in_front_of(&instance.url);
    let printer = instance.printer_at(&proxy.base_url());

    // Whatever the environment started, so that this walk starts its own.
    block_on(printer.cancel()).expect("the running print is cancelled");
    wait_for_job(
        instance,
        &PrinterState::Operational,
        "the print to be cancelled",
    );

    pause_a_job_still_starting(instance, &printer);

    // start — confirmed by the job snapshot naming the file that is running.
    block_on(printer.start(FileName::new(HOLD_FILE).expect("a file name")))
        .expect("the print starts");
    // The adapter reads `OctoPrint`'s `Starting` as printing, which it is to a
    // caller; but a pause asked of a job still starting is one `OctoPrint`
    // drops, so the walk also waits for the instance's own word `Printing`.
    wait::until("the started file to be printing", REACHED, || {
        let job = block_on(printer.job()).map_err(|error| error.to_string())?;
        let said = raw::get(instance, "/api/job")["state"].clone();
        if job.state == PrinterState::Printing
            && job.file_name.as_deref() == Some(HOLD_FILE)
            && said == "Printing"
        {
            Ok(())
        } else {
            Err(format!(
                "{:?} ({said}) printing {:?}",
                job.state, job.file_name
            ))
        }
    });

    // pause — confirmed by the printer snapshot.
    block_on(printer.pause()).expect("the print pauses");
    wait_for_printer(&printer, &PrinterState::Paused, "the printer to be paused");

    // resume — confirmed by the printer snapshot.
    block_on(printer.resume()).expect("the print resumes");
    wait_for_printer(
        &printer,
        &PrinterState::Printing,
        "the printer to be printing",
    );

    pin_the_feedrate(&proxy, &printer);
    pin_the_flowrate(&proxy, &printer);
    confirm_the_tool_target(instance, &printer);
    confirm_the_bed_target(instance, &printer);
    pin_the_fan(&proxy, &printer);
    pin_the_chamber_fans(&proxy, &printer);
    refuse_the_chamber_target_without_a_heated_chamber(&proxy, &printer);
    pin_the_position_report(&proxy, &printer);
    refuse_the_fan_where_there_is_none(instance);

    // cancel — confirmed by the job snapshot.
    block_on(printer.cancel()).expect("the print cancels");
    wait_for_job(
        instance,
        &PrinterState::Operational,
        "the print to be cancelled",
    );

    pin_the_moves(&proxy, &printer, instance);
}

/// How long the dwell queued ahead of a start holds the job `Starting`.
const STARTING_HOLD: &str = "G4 S3";

/// A pause asked of a job the instance is still starting pauses it.
///
/// `OctoPrint` stays `Starting` while it drains the commands queued ahead of
/// a job, and its move to `Printing` overwrites a pause asked meanwhile. A
/// dwell the machine is still carrying out when the job starts holds it
/// there, so the pause is asked of a job the instance itself says is
/// starting, and is confirmed by the printer snapshot. The job is cancelled
/// afterwards, leaving the instance idle.
fn pause_a_job_still_starting(instance: &Scripted, printer: &impl PrinterPort) {
    raw::post_json(
        instance,
        "/api/printer/command",
        &serde_json::json!({ "commands": [STARTING_HOLD] }),
    );
    block_on(printer.start(FileName::new(HOLD_FILE).expect("a file name")))
        .expect("the print starts");
    let said = raw::get(instance, "/api/job")["state"].clone();
    assert_eq!(
        said, "Starting",
        "the job was not still starting when the pause was asked, so nothing is proven"
    );

    block_on(printer.pause()).expect("the pause is taken");

    wait_for_printer(
        printer,
        &PrinterState::Paused,
        "the job paused while starting to be paused",
    );
    block_on(printer.cancel()).expect("the paused print is cancelled");
    wait_for_job(
        instance,
        &PrinterState::Operational,
        "the paused print to be cancelled",
    );
}

/// Every move and home of the closed vocabulary, through the print head's own
/// endpoint, each read back from the machine's own position report — taken
/// over the push socket, which the proxy does not carry, so from the instance
/// itself. Made idle, where `OctoPrint` takes a move.
fn pin_the_moves(proxy: &Proxy, printer: &impl PrinterPort, instance: &Scripted) {
    use printobserver_printer_api::{HomeAxes, PrinterCommand};

    let direct = instance.printer();
    let at = || block_on(direct.read_position()).expect("the position reads");
    let started = at();
    for (command, sent, reached) in [
        (
            PrinterCommand::MoveZ { mm: 5.0 },
            serde_json::json!({ "command": "jog", "z": 5.0 }),
            (started.x, started.y, started.z + 5.0),
        ),
        (
            PrinterCommand::MoveXy {
                x_mm: 10.0,
                y_mm: 20.0,
            },
            serde_json::json!({ "command": "jog", "x": 10.0, "y": 20.0, "absolute": true }),
            (10.0, 20.0, started.z + 5.0),
        ),
        (
            PrinterCommand::Home { axes: HomeAxes::Xy },
            serde_json::json!({ "command": "home", "axes": ["x", "y"] }),
            (0.0, 0.0, started.z + 5.0),
        ),
        (
            PrinterCommand::Home { axes: HomeAxes::Z },
            serde_json::json!({ "command": "home", "axes": ["z"] }),
            (0.0, 0.0, 0.0),
        ),
    ] {
        proxy.forget();
        block_on(printer.send_command(command)).expect("the move is accepted");
        let request = only(proxy, "the move");
        assert_eq!(request.path, "/api/printer/printhead", "{command:?}");
        assert_eq!(request.json(), sent, "{command:?}");
        wait::until("the move to be reported", REACHED, || {
            let now = at();
            let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
            if close(now.x, reached.0) && close(now.y, reached.1) && close(now.z, reached.2) {
                Ok(())
            } else {
                Err(format!("{now:?}, not {reached:?}"))
            }
        });
    }
}

/// The feedrate factor, in `OctoPrint`'s own units, at two distinct multipliers.
fn pin_the_feedrate(proxy: &Proxy, printer: &impl PrinterPort) {
    for (multiplier, expected) in [(1.5_f64, 150_i64), (0.8, 80)] {
        proxy.forget();
        block_on(printer.set_feedrate_factor(multiplier)).expect("the feedrate is accepted");
        let request = only(proxy, "the feedrate");
        assert_eq!(request.path, "/api/printer/printhead");
        assert_eq!(
            request.json()["factor"],
            serde_json::json!(expected),
            "a multiplier of {multiplier} is {expected} percent in OctoPrint's own units"
        );
    }
}

/// The flowrate factor, in `OctoPrint`'s own units, at two distinct multipliers.
fn pin_the_flowrate(proxy: &Proxy, printer: &impl PrinterPort) {
    for (multiplier, expected) in [(1.1_f64, 110_i64), (0.9, 90)] {
        proxy.forget();
        block_on(printer.set_flowrate_factor(multiplier)).expect("the flowrate is accepted");
        let request = only(proxy, "the flowrate");
        assert_eq!(request.path, "/api/printer/tool");
        assert_eq!(
            request.json()["factor"],
            serde_json::json!(expected),
            "a multiplier of {multiplier} is {expected} percent in OctoPrint's own units"
        );
    }
}

/// The tool's target, confirmed by the printer snapshot reporting it.
fn confirm_the_tool_target(instance: &Scripted, printer: &impl PrinterPort) {
    block_on(printer.set_tool_target_c(0, 205.0)).expect("the tool target is accepted");
    wait::until(
        "the tool to report the target it was given",
        REACHED,
        || {
            let snapshot = block_on(instance.printer().snapshot()).map_err(|e| e.to_string())?;
            let target = snapshot
                .tools
                .first()
                .and_then(|tool| tool.target_c)
                .map(|reported| reported.value());
            if target == Some(205.0) {
                Ok(())
            } else {
                Err(format!("a target of {target:?}"))
            }
        },
    );
    block_on(printer.set_tool_target_c(0, 0.0)).expect("the tool is turned back off");
}

/// The bed's target, confirmed by the printer snapshot reporting it.
fn confirm_the_bed_target(instance: &Scripted, printer: &impl PrinterPort) {
    block_on(printer.set_bed_target_c(55.0)).expect("the bed target is accepted");
    wait::until("the bed to report the target it was given", REACHED, || {
        let snapshot = block_on(instance.printer().snapshot()).map_err(|e| e.to_string())?;
        let target = snapshot
            .bed
            .and_then(|bed| bed.target_c)
            .map(|reported| reported.value());
        if target == Some(55.0) {
            Ok(())
        } else {
            Err(format!("a target of {target:?}"))
        }
    });
    block_on(printer.set_bed_target_c(0.0)).expect("the bed is turned back off");
}

/// The position report, as the one line this crate renders it to.
fn pin_the_position_report(proxy: &Proxy, printer: &impl PrinterPort) {
    proxy.forget();
    block_on(printer.send_command(printobserver_printer_api::PrinterCommand::ReportPosition))
        .expect("the position report is accepted");
    let request = only(proxy, "the position report");
    assert_eq!(request.path, "/api/printer/command");
    assert_eq!(request.json(), serde_json::json!({ "commands": ["M114"] }));
}

/// The fan, at two distinct percentages, as a command from this crate's own set.
fn pin_the_fan(proxy: &Proxy, printer: &impl PrinterPort) {
    let mut sent = Vec::new();
    for (percent, expected) in [(50.0_f64, 128_i64), (100.0, 255)] {
        proxy.forget();
        block_on(printer.set_fan_percent(percent)).expect("the fan is accepted");
        let request = only(proxy, "the fan");
        assert_eq!(request.path, "/api/printer/command");
        let body = request.json();
        let command = body["command"].as_str().expect("a command");
        assert!(
            COMMAND_SET.contains(&command),
            "{command:?} is not one of the commands this crate declares: {COMMAND_SET:?}"
        );
        assert_eq!(
            body["parameters"][FAN_PWM_PARAMETER],
            serde_json::json!(expected),
            "{percent} percent of full fan is a duty of {expected}"
        );
        sent.push(request.body.clone());
    }
    let without_digits =
        |body: &String| -> String { body.chars().filter(|c| !c.is_ascii_digit()).collect() };
    assert_eq!(
        without_digits(&sent[0]),
        without_digits(&sent[1]),
        "the two fan requests differ in something other than their number"
    );
}

/// The chamber's fans, held at a speed and handed back to the firmware, each
/// as a command from this crate's own set, which the instance takes.
fn pin_the_chamber_fans(proxy: &Proxy, printer: &impl PrinterPort) {
    for (mode, parameters) in [
        (
            ChamberFanMode::Percent { percent: 50.0 },
            serde_json::json!({ FAN_PWM_PARAMETER: 128 }),
        ),
        (ChamberFanMode::Automatic, serde_json::Value::Null),
    ] {
        proxy.forget();
        block_on(printer.set_chamber_fan(mode)).expect("the chamber fans are accepted");
        let request = only(proxy, "the chamber fans");
        assert_eq!(request.path, "/api/printer/command");
        let body = request.json();
        let command = body["command"].as_str().expect("a command");
        assert!(
            COMMAND_SET.contains(&command),
            "{command:?} is not one of the commands this crate declares: {COMMAND_SET:?}"
        );
        assert_eq!(body["parameters"], parameters, "{mode:?}");
    }
}

/// The chamber's target, asked of an instance whose printer profile says the
/// printer has no heated chamber — `OctoPrint`'s own default — is refused by
/// its chamber endpoint with a conflict, which is an answer rather than a
/// command dropped in silence.
fn refuse_the_chamber_target_without_a_heated_chamber(proxy: &Proxy, printer: &impl PrinterPort) {
    proxy.forget();
    let error = block_on(printer.set_chamber_target_c(35.0)).expect_err("a refusal");
    let request = only(proxy, "the chamber target");
    assert_eq!(request.path, "/api/printer/chamber");
    assert!(
        matches!(&error, PrinterError::StateConflict { .. }),
        "the chamber endpoint answered {error:?}"
    );
}

/// A machine whose operator says it has no fan answers unsupported.
fn refuse_the_fan_where_there_is_none(instance: &Scripted) {
    let printer = instance.printer_with_no_fan();

    let error = block_on(printer.set_fan_percent(50.0)).expect_err("a refusal");

    assert_eq!(
        error,
        PrinterError::Unsupported {
            adjustable: Adjustable::Fan,
        },
        "a machine with no fan answers unsupported, naming the adjustable"
    );
}

/// Wait for the printer snapshot to report one state.
fn wait_for_printer(printer: &impl PrinterPort, wanted: &PrinterState, describing: &str) {
    wait::until(describing, REACHED, || {
        let found = block_on(printer.snapshot())
            .map_err(|error| error.to_string())?
            .connection;
        if found == *wanted {
            Ok(())
        } else {
            Err(format!("{found:?}"))
        }
    });
}

/// Wait for the job snapshot to report one state.
fn wait_for_job(instance: &Scripted, wanted: &PrinterState, describing: &str) {
    let printer = instance.printer();
    wait::until(describing, REACHED, || {
        let found = block_on(printer.job())
            .map_err(|error| error.to_string())?
            .state;
        if found == *wanted {
            Ok(())
        } else {
            Err(format!("{found:?}"))
        }
    });
}

/// The one request the instance received since the record was cleared.
fn only(proxy: &Proxy, describing: &str) -> Recorded {
    let requests = proxy.requests();
    assert_eq!(
        requests.len(),
        1,
        "{describing} sent {} requests: {requests:?}",
        requests.len()
    );
    let request = requests.into_iter().next().expect("the one request");
    assert_eq!(
        request.header("content-type"),
        Some("application/json"),
        "{describing} did not reach the instance as JSON"
    );
    request
}
