//! What each action puts on the wire, and the conversions it puts there.
//!
//! The pins that matter — a factor in `OctoPrint`'s own units, a fan duty in the
//! firmware's — are made against a real `OctoPrint` by the integration tier.
//! What this journey adds is the arms that tier cannot reach: a machine with no
//! fan, a multiplier that denotes no whole percentage, a file name that has to
//! be escaped into its path segment.

use printobserver_octoprint::{
    CHAMBER_FAN_AUTOMATIC_COMMAND, CHAMBER_FAN_SET_COMMAND, COMMAND_SET, FAN_PWM_PARAMETER,
    FAN_SET_COMMAND, FanSupport, INPUT_SHAPING_AXIS_COMMAND, INPUT_SHAPING_COMMAND,
    OctoPrintConfig, OctoPrintPrinter, fan_pwm_of_percent, fraction_of_completion,
    percent_of_multiplier,
};
use printobserver_printer_api::{
    Adjustable, ChamberFanMode, InputShaping, PrinterCommand, ShapedAxis,
};
use printobserver_printer_api::{PrinterError, PrinterPort as _};
use printobserver_types::FileName;
use printobserver_types::contract::Sample as _;
use serde_json::json;

use crate::block_on::block_on;
use crate::numbers::exactly;
use crate::received::Recorded;
use crate::stub::{Reply, Stub};

/// A printer against a server accepting every action the way `OctoPrint` does.
fn accepting() -> (Stub, OctoPrintPrinter) {
    let stub = Stub::always(Reply::Empty(204));
    let config = OctoPrintConfig::new(&stub.base_url(), "test-key").expect("a configuration");
    (stub, OctoPrintPrinter::new(config))
}

/// Pausing reads the job's state, then asks the job endpoint to pause.
///
/// The read says nothing this port can use — an empty answer — so it is no
/// reason to withhold the pause.
#[test]
fn pausing_asks_the_job_endpoint_for_the_pause_action() {
    let (stub, printer) = accepting();

    block_on(printer.pause()).expect("the pause is accepted");

    let requests = stub.requests();
    let asked: Vec<(&str, &str)> = requests
        .iter()
        .map(|request| (request.method.as_str(), request.path.as_str()))
        .collect();
    assert_eq!(asked, [("GET", "/api/job"), ("POST", "/api/job")]);
    assert_eq!(
        requests[1].json(),
        json!({"command": "pause", "action": "pause"})
    );
}

/// An instance answering its job state as `starting` until `begins` reads,
/// then `Printing`, and taking every pause.
fn starting_for(begins: usize) -> Stub {
    let reads = std::sync::atomic::AtomicUsize::new(0);
    Stub::start(move |request| {
        if request.method != "GET" {
            return Reply::Empty(204);
        }
        let read = reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let state = if read < begins {
            "Starting"
        } else {
            "Printing"
        };
        Reply::Body(200, json!({ "state": state }).to_string())
    })
}

/// A pause asked of a job the instance is still starting waits for it to
/// begin, since `OctoPrint` drops a pause asked while it is starting.
#[test]
fn a_pause_waits_for_a_job_still_starting_to_begin() {
    let stub = starting_for(3);
    let config = OctoPrintConfig::new(&stub.base_url(), "test-key").expect("a configuration");
    let printer = OctoPrintPrinter::new(config);

    block_on(printer.pause()).expect("the pause is accepted");

    let asked: Vec<String> = stub
        .requests()
        .iter()
        .map(|request| request.method.clone())
        .collect();
    assert_eq!(asked, ["GET", "GET", "GET", "GET", "POST"]);
}

/// A job that never begins is refused a pause rather than sent one the
/// instance would drop.
#[test]
fn a_job_that_never_begins_is_not_sent_a_pause() {
    let stub = starting_for(usize::MAX);
    let config = OctoPrintConfig::new(&stub.base_url(), "test-key").expect("a configuration");
    let printer = OctoPrintPrinter::new(config);

    let error = block_on(printer.pause()).expect_err("a refusal");

    assert!(
        matches!(&error, PrinterError::StateConflict { detail } if detail.contains("still starting")),
        "{error:?}"
    );
    assert!(
        stub.requests()
            .iter()
            .all(|request| request.method == "GET"),
        "a pause was sent to a job still starting"
    );
}

/// Resuming asks the same endpoint for the other action.
#[test]
fn resuming_asks_the_job_endpoint_for_the_resume_action() {
    let (stub, printer) = accepting();

    block_on(printer.resume()).expect("the resume is accepted");

    assert_eq!(
        stub.only_request().json(),
        json!({"command": "pause", "action": "resume"})
    );
}

/// Cancelling asks the job endpoint to cancel.
#[test]
fn cancelling_asks_the_job_endpoint_to_cancel() {
    let (stub, printer) = accepting();

    block_on(printer.cancel()).expect("the cancel is accepted");

    assert_eq!(stub.only_request().json(), json!({"command": "cancel"}));
}

/// Starting selects the named file, then starts what is selected.
#[test]
fn starting_selects_the_named_file_and_then_starts_it() {
    let (stub, printer) = accepting();

    block_on(printer.start(FileName::new("hold.gcode").expect("a file name")))
        .expect("the start is accepted");

    let requests = stub.requests();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(requests[0].path, "/api/files/local/hold.gcode");
    assert_eq!(
        requests[0].json(),
        json!({"command": "select", "print": false})
    );
    assert_eq!(requests[1].path, "/api/job");
    assert_eq!(requests[1].json(), json!({"command": "start"}));
}

/// A legal file name that is not a legal path segment is escaped into one.
#[test]
fn a_file_name_needing_escaping_is_escaped_into_its_segment() {
    let (stub, printer) = accepting();

    block_on(printer.start(FileName::new("a b?c#d&e.gcode").expect("a file name")))
        .expect("the start is accepted");

    assert_eq!(
        stub.requests()[0].path,
        "/api/files/local/a%20b%3Fc%23d%26e.gcode",
        "every byte outside the unreserved set is escaped"
    );
}

/// A start whose selection is refused does not go on to start anything.
#[test]
fn a_start_whose_selection_is_refused_starts_nothing() {
    let stub = Stub::always(Reply::Body(404, "Unknown file".to_owned()));
    let config = OctoPrintConfig::new(&stub.base_url(), "test-key").expect("a configuration");
    let printer = OctoPrintPrinter::new(config);

    let error = block_on(printer.start(FileName::new("gone.gcode").expect("a file name")))
        .expect_err("a refusal");

    assert!(
        matches!(error, PrinterError::Refused { status: 404, .. }),
        "{error:?}"
    );
    assert_eq!(stub.requests().len(), 1, "nothing was started");
}

/// The feedrate goes to the print head as a whole-number percentage.
#[test]
fn the_feedrate_goes_to_the_print_head_as_a_whole_percentage() {
    let (stub, printer) = accepting();

    block_on(printer.set_feedrate_factor(1.5)).expect("the feedrate is accepted");

    let request = stub.only_request();
    assert_eq!(request.path, "/api/printer/printhead");
    assert_eq!(
        request.json(),
        json!({"command": "feedrate", "factor": 150})
    );
    assert!(
        !request.body.contains("150.0"),
        "OctoPrint reads a fractional factor as a multiplier: {}",
        request.body
    );
}

/// The flowrate goes to the tool endpoint as a whole-number percentage.
#[test]
fn the_flowrate_goes_to_the_tool_endpoint_as_a_whole_percentage() {
    let (stub, printer) = accepting();

    block_on(printer.set_flowrate_factor(0.9)).expect("the flowrate is accepted");

    let request = stub.only_request();
    assert_eq!(request.path, "/api/printer/tool");
    assert_eq!(request.json(), json!({"command": "flowrate", "factor": 90}));
}

/// A tool's target goes to the tool endpoint keyed by the printer's own number.
#[test]
fn a_tool_target_is_keyed_by_the_printer_s_own_tool_number() {
    let (stub, printer) = accepting();

    block_on(printer.set_tool_target_c(1, 215.5)).expect("the target is accepted");

    let request = stub.only_request();
    assert_eq!(request.path, "/api/printer/tool");
    assert_eq!(
        request.json(),
        json!({"command": "target", "targets": {"tool1": 215.5}})
    );
}

/// The bed's target goes to the bed endpoint.
#[test]
fn a_bed_target_goes_to_the_bed_endpoint() {
    let (stub, printer) = accepting();

    block_on(printer.set_bed_target_c(60.0)).expect("the target is accepted");

    let request = stub.only_request();
    assert_eq!(request.path, "/api/printer/bed");
    assert_eq!(request.json(), json!({"command": "target", "target": 60.0}));
}

/// The chamber's target goes to the chamber endpoint, whose answer is the
/// instance's own: a refusal there is an answer rather than silence.
#[test]
fn a_chamber_target_goes_to_the_chamber_endpoint() {
    let (stub, printer) = accepting();

    block_on(printer.set_chamber_target_c(35.0)).expect("the target is accepted");

    let request = stub.only_request();
    assert_eq!(request.path, "/api/printer/chamber");
    assert_eq!(request.json(), json!({"command": "target", "target": 35.0}));
}

/// The chamber's fans are this crate's own two commands: a held speed carrying
/// a duty and no text, and the return to the firmware's control carrying
/// nothing.
#[test]
fn the_chamber_fans_are_this_crate_s_own_commands() {
    let (stub, printer) = accepting();

    block_on(printer.set_chamber_fan(ChamberFanMode::Percent { percent: 50.0 }))
        .expect("the speed is accepted");
    block_on(printer.set_chamber_fan(ChamberFanMode::Automatic)).expect("the mode is accepted");

    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert_eq!(request.path, "/api/printer/command");
        let command = request.json()["command"]
            .as_str()
            .expect("a command")
            .to_owned();
        assert!(
            COMMAND_SET.contains(&command.as_str()),
            "{command:?} is not one of {COMMAND_SET:?}"
        );
    }
    assert_eq!(
        requests[0].json(),
        json!({"command": CHAMBER_FAN_SET_COMMAND, "parameters": {FAN_PWM_PARAMETER: 128}})
    );
    assert_eq!(
        requests[1].json(),
        json!({"command": CHAMBER_FAN_AUTOMATIC_COMMAND})
    );
}

/// The fan is one of this crate's own commands, carrying a duty and no text.
#[test]
fn the_fan_is_one_of_this_crate_s_own_commands_carrying_a_duty() {
    let (stub, printer) = accepting();

    block_on(printer.set_fan_percent(50.0)).expect("the fan is accepted");
    block_on(printer.set_fan_percent(100.0)).expect("the fan is accepted");

    let requests = stub.requests();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert_eq!(request.path, "/api/printer/command");
        let sent = request.json();
        let command = sent["command"].as_str().expect("a command");
        assert!(
            COMMAND_SET.contains(&command),
            "{command:?} is not one of {COMMAND_SET:?}"
        );
    }
    assert_eq!(
        requests[0].json()["parameters"][FAN_PWM_PARAMETER],
        json!(128),
        "half of full fan rounds half away from zero, so 127.5 is 128"
    );
    assert_eq!(
        requests[1].json()["parameters"][FAN_PWM_PARAMETER],
        json!(255)
    );
    assert_eq!(
        non_numeric(&requests[0]),
        non_numeric(&requests[1]),
        "the two fan requests differ in their number and in nothing else"
    );
}

/// A machine whose operator says it has no fan is asked for nothing.
#[test]
fn a_machine_with_no_fan_answers_unsupported_and_is_asked_for_nothing() {
    let stub = Stub::always(Reply::Empty(204));
    let config = OctoPrintConfig::new(&stub.base_url(), "test-key")
        .expect("a configuration")
        .with_fan(FanSupport::Absent);
    let printer = OctoPrintPrinter::new(config);

    let error = block_on(printer.set_fan_percent(50.0)).expect_err("a refusal");

    assert_eq!(
        error,
        PrinterError::Unsupported {
            adjustable: Adjustable::Fan,
        }
    );
    assert!(
        stub.requests().is_empty(),
        "a machine with no fan was sent something: {:?}",
        stub.requests()
    );
}

/// The completion conversion is a division by a hundred, in that direction.
#[test]
fn the_completion_conversion_divides_the_reported_percentage() {
    exactly(
        "no progress as a fraction",
        fraction_of_completion(0.0),
        0.0,
    );
    exactly(
        "12.5 percent as a fraction",
        fraction_of_completion(12.5),
        0.125,
    );
    exactly(
        "a finished print as a fraction",
        fraction_of_completion(100.0),
        1.0,
    );
}

/// The factor conversion multiplies by a hundred, in that direction, and rounds
/// half away from zero.
#[test]
fn the_factor_conversion_answers_a_whole_percentage() {
    assert_eq!(percent_of_multiplier(1.0), 100);
    assert_eq!(percent_of_multiplier(1.5), 150);
    assert_eq!(
        percent_of_multiplier(0.755),
        76,
        "75.5 rounds away from zero"
    );
    assert_eq!(
        percent_of_multiplier(f64::NAN),
        0,
        "a multiplier that is no number denotes no percentage OctoPrint accepts"
    );
    assert_eq!(percent_of_multiplier(f64::INFINITY), 0);
    assert_eq!(
        percent_of_multiplier(1e30),
        0,
        "a magnitude no integer holds is refused rather than saturated"
    );
}

/// The fan conversion scales a percentage onto the duty range and clamps to it.
#[test]
fn the_fan_conversion_scales_onto_the_duty_range() {
    assert_eq!(fan_pwm_of_percent(0.0), 0);
    assert_eq!(fan_pwm_of_percent(50.0), 128);
    assert_eq!(fan_pwm_of_percent(100.0), 255);
    assert_eq!(fan_pwm_of_percent(40.0), 102);
    assert_eq!(fan_pwm_of_percent(1000.0), 255, "clamped to full fan");
    assert_eq!(fan_pwm_of_percent(-50.0), 0, "clamped to no fan");
    assert_eq!(fan_pwm_of_percent(f64::NAN), 0);
}

/// Each fan command names its own parameter, so the number is never in the
/// text, and the chamber fans' return to the firmware carries no number.
#[test]
fn the_fan_command_carries_its_number_in_a_named_parameter() {
    for command in [FAN_SET_COMMAND, CHAMBER_FAN_SET_COMMAND] {
        assert!(
            command.contains(&format!("%({FAN_PWM_PARAMETER})s")),
            "{command}"
        );
    }
    assert!(
        !CHAMBER_FAN_AUTOMATIC_COMMAND
            .chars()
            .any(|character| character == '%'),
        "{CHAMBER_FAN_AUTOMATIC_COMMAND}"
    );
    assert_eq!(
        COMMAND_SET,
        [
            FAN_SET_COMMAND,
            CHAMBER_FAN_SET_COMMAND,
            CHAMBER_FAN_AUTOMATIC_COMMAND,
            INPUT_SHAPING_AXIS_COMMAND,
            INPUT_SHAPING_COMMAND,
        ]
    );
}

/// Input shaping is one of this crate's own commands, with an axis or
/// without, its type, frequency and damping each in a parameter of its own;
/// one that leaves a value out, or gives a frequency or damping no shaper can
/// hold, is refused and sends nothing.
#[test]
fn input_shaping_is_this_crate_s_own_command_carrying_its_numbers() {
    let (stub, printer) = accepting();

    block_on(
        printer.send_command(PrinterCommand::InputShaping(InputShaping {
            axis: Some(ShapedAxis::X),
            shaper: Some(2),
            frequency_hz: Some(49.4),
            damping: Some(0.04),
        })),
    )
    .expect("one axis is accepted");
    block_on(
        printer.send_command(PrinterCommand::InputShaping(InputShaping {
            axis: None,
            shaper: Some(1),
            frequency_hz: Some(40.0),
            damping: Some(0.1),
        })),
    )
    .expect("both axes are accepted");
    let incomplete = block_on(
        printer.send_command(PrinterCommand::InputShaping(InputShaping {
            frequency_hz: None,
            ..InputShaping::sample_full()
        })),
    )
    .expect_err("a value left out is refused");
    assert!(
        matches!(incomplete, PrinterError::Refused { status: 400, .. }),
        "{incomplete:?}"
    );
    for (frequency_hz, damping) in [
        (0.0, 0.04),
        (-40.0, 0.04),
        (49.4, 1.0),
        (49.4, -0.1),
        (f64::NAN, 0.04),
        (49.4, f64::INFINITY),
    ] {
        let outside = block_on(
            printer.send_command(PrinterCommand::InputShaping(InputShaping {
                frequency_hz: Some(frequency_hz),
                damping: Some(damping),
                ..InputShaping::sample_full()
            })),
        )
        .expect_err("a value outside its domain is refused");
        assert!(
            matches!(outside, PrinterError::Refused { status: 400, .. }),
            "F{frequency_hz} D{damping}: {outside:?}"
        );
    }

    let requests = stub.requests();
    assert_eq!(requests.len(), 2, "the refused ones reached nothing");
    for request in &requests {
        assert_eq!(request.path, "/api/printer/command");
        let command = request.json()["command"]
            .as_str()
            .expect("a command")
            .to_owned();
        assert!(
            COMMAND_SET.contains(&command.as_str()),
            "{command:?} is not one of {COMMAND_SET:?}"
        );
    }
    assert_eq!(
        requests[0].json(),
        json!({"command": INPUT_SHAPING_AXIS_COMMAND, "parameters": {
            "axis": "X", "shaper": 2, "frequency_hz": 49.4, "damping": 0.04,
        }})
    );
    assert_eq!(
        requests[1].json(),
        json!({"command": INPUT_SHAPING_COMMAND, "parameters": {
            "shaper": 1, "frequency_hz": 40.0, "damping": 0.1,
        }})
    );
}

/// One request with every digit removed, which is everything a caller must not
/// be able to change.
fn non_numeric(request: &Recorded) -> String {
    request
        .body
        .chars()
        .filter(|character| !character.is_ascii_digit())
        .collect()
}
