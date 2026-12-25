//! The cross-product walk, and the three things every point of it carries.
//!
//! For each invocation: it succeeded, its process tree connected to no endpoint
//! but the configured one, the request the server received is the one that
//! command makes carrying the caller's own values, and the effect is confirmed
//! by reading it back through this same surface with those same values in the
//! record.
//!
//! # What "the effect" is, and what it is not
//!
//! A request written into the history is not an effect: `ActionRequested` is
//! appended **before** the machine is asked, so a command whose action reached
//! a machine that did nothing records one just the same. What is asserted here
//! is the resulting state or the changed record:
//!
//! * the machine reports the state that action produces — waited for, because a
//!   machine takes its own time, and never asked for, because asking would be
//!   the journey producing the effect it is checking;
//! * an adjustment's bounded intervention, carrying the caller's own value;
//! * a start's manifest, read back **whole** rather than by one field;
//! * and, for every action alike, `ActionExecuted` against that same action —
//!   the record written only once the printer port took it.
//!
//! `journeys/tainting.rs` drives all of it over a machine that answers success
//! and changes nothing, which is the no-op this exists to refuse.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;

use printobserver_server::{Located, ValueKind};
use printobserver_types::serde_json::{Map, Value};

use crate::machine::Reports;
use crate::proxy::Received;
use crate::traced::Ran;
use crate::walk::{self, Driven, Invocation, as_sent};
use crate::world::World;

use super::answers::{answered, at};
use super::running;

/// How much of each command's cross-product a walk drives.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Every point of it.
    Every,
    /// The covering points alone ([`walk::covering`]), for a world whose
    /// machine takes its own time over each.
    Covering,
}

/// Drive every point of the cross-product, or its covering points, and hold
/// each to all of it.
pub fn the_cross_product_walk(world: &World, reach: Reach) {
    let driven = walk::walk(world);
    let uncovered = walk::covers(&driven, world);
    assert!(
        uncovered.is_empty(),
        "this walk does not cover the surface it claims to: {uncovered:#?}"
    );

    for planned in &driven {
        let points = walk::invocations(planned, world);
        let chosen = match reach {
            Reach::Every => (0..points.len()).collect(),
            Reach::Covering => walk::covering(&points),
        };
        for index in chosen {
            // Before every invocation rather than once per command: a real
            // machine is moved by the command that just ran, so the next
            // invocation of that same command needs it put back — and a heater
            // it already holds the asked-for value on would let a command that
            // did nothing pass. Putting it back running after a cancel is a
            // job of its own, so the invocation is about the print it is now.
            world.wants(planned.reports);
            world.prepare_ledger_for(&planned.command.name);
            let one = &walk::about_now(planned, world);
            let invocation = walk::invocations(one, world).swap_remove(index);
            starting_from_somewhere_else(world, &one.command.name);
            let ran = drive(world, &invocation);
            let received = world.proxy.the_one_request();
            the_request_carries_the_callers_values(one, &received);
            the_effect_is_confirmed_by_reading_it_back(world, one, &invocation, &ran);
        }
    }
}

/// Start a print through this program, as the walk does, and follow it.
///
/// A journey run over a world of its own rather than after the walk starts
/// from where the walk leaves every journey after it: on a print this program
/// started, which the supervisor's record and this world agree is the running
/// one. The world's own seeded print is not that — the supervisor opens a
/// print of its own for the machine's job on the first action it takes — so a
/// journey about it would read one print and act on another.
///
/// # Panics
///
/// Panics when the walk drives no `start-print`, or when the start fails any
/// assertion the walk holds it to.
pub fn on_a_print_this_program_started(world: &World) {
    let planned = walk::walk(world)
        .into_iter()
        .find(|one| one.command.name == "start-print")
        .expect("the walk drives `start-print`");
    world.wants(planned.reports);
    let one = &walk::about_now(&planned, world);
    let points = walk::invocations(one, world);
    let index = walk::covering(&points)
        .into_iter()
        .next()
        .expect("`start-print` has a covering invocation");
    let invocation = walk::invocations(one, world).swap_remove(index);
    let ran = drive(world, &invocation);
    let received = world.proxy.the_one_request();
    the_request_carries_the_callers_values(one, &received);
    the_effect_is_confirmed_by_reading_it_back(world, one, &invocation, &ran);
}

/// One invocation, run and held to the two things every run is held to.
pub fn drive(world: &World, invocation: &Invocation) -> Ran {
    world.proxy.forget();
    let ran = running::run(world, invocation);
    assert_eq!(
        ran.code,
        Some(0),
        "{:?} did not succeed: {}",
        invocation.arguments,
        ran.said()
    );
    only_the_configured_endpoint(world.proxy.address, &ran);
    ran
}

/// One invocation's process tree reached nothing but the configured address.
pub fn only_the_configured_endpoint(configured: SocketAddr, ran: &Ran) {
    let expected: BTreeSet<SocketAddr> = [configured].into_iter().collect();
    assert_eq!(
        ran.connected, expected,
        "{:?} connected to something other than the supervisor it was configured with",
        ran.arguments
    );
}

/// The request that arrived is the one this command makes, with these values.
pub fn the_request_carries_the_callers_values(one: &Driven, received: &Received) {
    let operation = one.operation();
    assert_eq!(
        received.method,
        operation.method.as_str(),
        "`{}` made a {} request",
        one.command.name,
        received.method
    );
    assert_eq!(
        received.target,
        expected_target(one),
        "`{}` asked for something other than what its caller named",
        one.command.name
    );
    assert_eq!(
        body_of(received),
        expected_body(one),
        "`{}` sent a body other than the values its caller gave",
        one.command.name
    );
}

/// The target one command's own values name.
fn expected_target(one: &Driven) -> String {
    let mut target = one.operation().full_path();
    let mut asked = Vec::new();
    for field in &one.command.fields {
        let Some(text) = one.given(&field.parameter.name) else {
            continue;
        };
        match field.parameter.located {
            Located::Path => {
                target = target.replace(&format!("{{{}}}", field.parameter.name), &text);
            }
            Located::Query => asked.push(format!("{}={text}", field.parameter.name)),
            Located::Body => {}
        }
    }
    if asked.is_empty() {
        target
    } else {
        format!("{target}?{}", asked.join("&"))
    }
}

/// The body one command's own values make.
fn expected_body(one: &Driven) -> Value {
    if one.operation().accepts.is_none() {
        return Value::Null;
    }
    let carried: Map<String, Value> = one
        .command
        .fields
        .iter()
        .filter(|field| field.parameter.located == Located::Body)
        .filter_map(|field| {
            one.given(&field.parameter.name).map(|text| {
                (
                    field.parameter.name.clone(),
                    as_sent(field.parameter.kind, &text),
                )
            })
        })
        .collect();
    Value::Object(carried)
}

/// The body that arrived, as a document.
fn body_of(received: &Received) -> Value {
    if received.body.is_empty() {
        return Value::Null;
    }
    printobserver_types::serde_json::from_str(&received.body).unwrap_or_else(|error| {
        panic!(
            "the body that arrived is not a document ({error}): {}",
            received.body
        )
    })
}

/// What one command did, read back through this same surface.
pub fn the_effect_is_confirmed_by_reading_it_back(
    world: &World,
    one: &Driven,
    invocation: &Invocation,
    ran: &Ran,
) {
    let said = answered(ran, invocation.machine_readable);
    if one.command.name == "start-print" {
        // A start opens a print of its own, and what follows is about it.
        world.follows(&at(&said, "record.print_id"));
    }
    match one.command.name.as_str() {
        "prints" => {
            assert_eq!(
                said.get("active"),
                Some(&world.print_id()),
                "the listing did not name this world's print as the running job's: {said:#?}"
            );
            assert!(
                said.iter().any(|(key, value)| key.starts_with("prints.")
                    && key.rsplit('.').next() == Some("id")
                    && *value == world.print_id()),
                "the listing does not carry this world's print: {said:#?}"
            );
        }
        "status" => {
            assert_eq!(at(&said, "print.id"), world.print_id());
            assert!(
                said.contains_key("printer.connection") && said.contains_key("job.state"),
                "a status read answered no printer and no job: {said:#?}"
            );
        }
        "context" => assert_eq!(at(&said, "context.print.id"), world.print_id()),
        "image" => assert_eq!(at(&said, "record.id"), world.image_id),
        "history" => the_history_it_answers_is_this_prints(world, &said),
        "look" => the_look_took_this_worlds_frame(world, &said),
        "events" => the_events_it_answers_are_this_prints_of_its_kind(world, &said),
        // A write and the read beside it are confirmed the same way and
        // deliberately so: what a write did is what the read answers, and the
        // manifest both are about is the one the write drove. What is compared
        // is **this invocation's own** answer, so every point of the
        // cross-product is held to it rather than one default-form read
        // standing in for all of them.
        "manifest-get" | "manifest-set" => {
            let written = walk::manifest_of(
                "manifest-set",
                MANIFEST_SET_FEEDRATE,
                &world.printable_file(),
            );
            this_answer_carries_the_manifest(&one.command.name, &said, &written);
            if one.command.name == "manifest-set" {
                the_manifest_it_answers_is_the_one_that_was_written(world, &written);
            }
        }
        "spools" => the_listing_names_the_walks_spool(world, &said),
        "spool" => {
            assert_eq!(at(&said, "spool.id"), world.spool_id(), "{said:#?}");
            assert_eq!(
                at(&said, "spool.name"),
                crate::world::WALK_SPOOL,
                "{said:#?}"
            );
            assert!(said.contains_key("recent.0.kind"), "{said:#?}");
        }
        "printer-history" => the_history_answers_the_walks_registration(world, &said),
        "preflight" => assert_eq!(
            at(&said, "preflight.file_name"),
            world.printable_file(),
            "{said:#?}"
        ),
        "register-spool" | "load-spool" | "unload-spool" | "adjust-spool" | "retire-spool" => {
            the_ledger_carried_it_out(world, one, &said);
        }
        "recover-status" => {
            assert_eq!(at(&said, "actions.0.action"), "recover_lift", "{said:#?}");
            assert_eq!(at(&said, "z_home.x"), "100.0", "{said:#?}");
        }
        "hold-setting" => the_setting_is_kept(world, one, &said),
        "report-fans" => the_reading_is_shown(world, one, &said),
        "bed-clear" => the_word_was_recorded(world, one, &said),
        "recheck-camera" => the_fresh_frame_was_kept(world, &said),
        "check-camera" => the_camera_check_was_recorded(world, one, &said),
        "check-harness" => the_check_found_no_harness_to_run(&said),
        "check-detector" => the_check_found_no_obico_api(&said),
        "check-resume" => the_check_found_nothing_to_resume(&said),
        recovering if recovering.starts_with("recover-") => {
            the_recovery_was_carried_out(one, &said);
        }
        _ => the_action_was_carried_out(world, one, &said),
    }
}

/// A check of the harness, by a supervisor with nothing on its path: no status
/// command could be asked, so the sign-in is unknown, and the turn failed for
/// want of a program to run. The journeys in `checking_harness.rs` drive every
/// answer against a stand-in harness; this holds the walk's own.
fn the_check_found_no_harness_to_run(said: &BTreeMap<String, String>) {
    assert_eq!(at(said, "ready"), "false", "{said:#?}");
    assert_eq!(at(said, "harness"), "claude-code", "{said:#?}");
    assert_eq!(at(said, "signed_in"), "unknown", "{said:#?}");
    assert_eq!(at(said, "turn"), "failed", "{said:#?}");
    assert!(
        at(said, "reason")
            == "The claude-code harness could not run its check turn: its program was not found.",
        "{said:#?}"
    );
    assert!(
        at(said, "next_step").contains("`printobserver check-harness` again"),
        "{said:#?}"
    );
}

/// A check before a resume of a print that is printing: nothing holds it, so
/// there is nothing to resume, and nothing is put back. The server's own
/// `resume_restoring.rs` journeys drive every other answer against the
/// scripted `OctoPrint`; this holds the walk's own.
fn the_check_found_nothing_to_resume(said: &BTreeMap<String, String>) {
    assert_eq!(at(said, "ready"), "false", "{said:#?}");
    assert_eq!(at(said, "next_step"), "wait", "{said:#?}");
    assert_eq!(at(said, "reasons.0"), "not_paused", "{said:#?}");
    assert_eq!(at(said, "held_by"), "null", "{said:#?}");
    assert!(
        at(said, "message").contains("nothing to resume"),
        "{said:#?}"
    );
}

/// A check of the failure detector's record, by a supervisor configured with
/// no `Obico` API: no printer is known, and the next step names the settings
/// that would read one. The server's own `detector.rs` journeys drive every
/// other answer against a stand-in `Obico`; this holds the walk's own.
fn the_check_found_no_obico_api(said: &BTreeMap<String, String>) {
    assert_eq!(at(said, "ready"), "false", "{said:#?}");
    assert_eq!(at(said, "printer_source"), "none", "{said:#?}");
    assert!(
        at(said, "reason").contains("No Obico API is configured"),
        "{said:#?}"
    );
    assert!(
        at(said, "next_step").contains("access_token under [obico]"),
        "{said:#?}"
    );
}

/// A recheck of the camera kept the frame this world's camera gave, at the
/// path it answers. This world configures no calibration, so nothing could be
/// judged of it and it is answered as the whole frame, saying so.
fn the_fresh_frame_was_kept(world: &World, said: &BTreeMap<String, String>) {
    let bytes = std::fs::read(at(said, "frame_path")).expect("the frame's path opens");
    assert_eq!(
        bytes,
        crate::world::FRAME_BYTES,
        "the frame's path holds other bytes"
    );
    assert_eq!(at(said, "image_kind"), "whole_frame", "{said:#?}");
    assert_eq!(
        at(said, "image_fallback.code"),
        "no_calibration",
        "{said:#?}"
    );
    assert_eq!(at(said, "alignment.verdict"), "unavailable", "{said:#?}");
    assert!(
        world
            .camera
            .received()
            .iter()
            .any(|head| head.starts_with(&format!("GET {} ", crate::world::FRAME_PATH))),
        "the frame was not fetched from this world's camera"
    );
}

/// A check of the camera took this world's frame, kept it at the path it
/// answers, and was recorded as the printer's with the caller's sheet and bed
/// height. This world configures no calibration, so no frame can be held to
/// one: the check is unavailable for that, carries nothing measured, and names
/// deploying a calibration or making one as the way out.
fn the_camera_check_was_recorded(world: &World, one: &Driven, said: &BTreeMap<String, String>) {
    assert_eq!(at(said, "verdict"), "unavailable", "{said:#?}");
    assert_eq!(
        at(said, "unavailable_reason"),
        "no_calibration",
        "{said:#?}"
    );
    assert_eq!(at(said, "sheet"), one.text("sheet"), "{said:#?}");
    assert_eq!(
        at(said, "bed_z_mm").parse::<f64>().ok(),
        one.text("bed_z_mm").parse::<f64>().ok(),
        "{said:#?}"
    );
    assert!(!said.contains_key("correction"), "{said:#?}");
    let bytes = std::fs::read(at(said, "image_path")).expect("the frame's path opens");
    assert_eq!(bytes, crate::world::FRAME_BYTES, "{said:#?}");
    let message = at(said, "message");
    assert!(
        message.contains("no calibration is configured")
            && message.contains("deploy this printer's calibration")
            && message.contains("run a calibration to create one"),
        "{said:#?}"
    );
    let read = running::read(
        world,
        &[
            "printer-history",
            "--kinds",
            "camera_checked",
            "--limit",
            "1",
        ],
    );
    assert_eq!(
        read.pointer("/events/0/payload/camera_check/id")
            .and_then(Value::as_str),
        Some(at(said, "id").as_str()),
        "the printer history does not read the check back: {read}"
    );
}

/// The setting was kept with the caller's own reason, and the print's context
/// names it as kept.
fn the_setting_is_kept(world: &World, one: &Driven, said: &BTreeMap<String, String>) {
    for field in ["setting", "held", "reason"] {
        assert_eq!(at(said, field), one.text(field), "{said:#?}");
    }
    let read = running::read(world, &["context", "--print-id", &world.print_id()]);
    assert_eq!(
        read.pointer("/context/held_settings/0/setting")
            .and_then(Value::as_str),
        Some(one.text("setting").as_str()),
        "the context does not name the setting kept: {read}"
    );
}

/// The reading was taken as it was given, and the print's context shows it.
fn the_reading_is_shown(world: &World, one: &Driven, said: &BTreeMap<String, String>) {
    let read = running::read(world, &["context", "--print-id", &world.print_id()]);
    for field in [
        "chamber_1_percent",
        "chamber_1_rpm",
        "chamber_2_percent",
        "chamber_2_rpm",
        "filtration_percent",
        "filtration_rpm",
    ] {
        let given = one.text(field).parse::<f64>().ok();
        assert_eq!(at(said, field).parse::<f64>().ok(), given, "{said:#?}");
        assert_eq!(
            read.pointer(&format!("/context/printer_fans/{field}"))
                .and_then(Value::as_f64),
            given,
            "the context does not show `{field}` as it was read: {read}"
        );
    }
}

/// The operator's word that the bed is clear was recorded with the caller's
/// own reason, as the operator's and no print's, and the printer history
/// reads it back as the newest of its kind.
fn the_word_was_recorded(world: &World, one: &Driven, said: &BTreeMap<String, String>) {
    assert_eq!(at(said, "event.kind"), "bed_clear_asserted", "{said:#?}");
    assert_eq!(at(said, "event.payload.actor"), "operator", "{said:#?}");
    assert_eq!(
        at(said, "event.payload.reason"),
        one.text("reason"),
        "{said:#?}"
    );
    let read = running::read(
        world,
        &[
            "printer-history",
            "--kinds",
            "bed_clear_asserted",
            "--limit",
            "1",
        ],
    );
    assert_eq!(
        read.pointer("/events/0/id").and_then(Value::as_str),
        Some(at(said, "event.id").as_str()),
        "the printer history does not read the word back: {read}"
    );
}

/// One recovery reached the machine and the machine took it, recorded as the
/// action this invocation named, carrying its reason, with no print.
fn the_recovery_was_carried_out(one: &Driven, said: &BTreeMap<String, String>) {
    let action = one.command.name.replace('-', "_");
    assert_eq!(at(said, "decision.executed"), "succeeded", "{said:#?}");
    assert_eq!(at(said, "action.action"), action, "{said:#?}");
    assert_eq!(at(said, "events.0.kind"), "recovery_requested", "{said:#?}");
    assert_eq!(at(said, "events.1.kind"), "recovery_executed", "{said:#?}");
    assert_eq!(
        at(said, "events.1.payload.reason"),
        one.text("reason"),
        "{said:#?}"
    );
    assert!(
        !said.contains_key("events.1.print_id")
            || said.get("events.1.print_id").map(String::as_str) == Some("null"),
        "a recovery was recorded against a print: {said:#?}"
    );
}

/// The spools listing names the walk's spool, with one line for every spool
/// it lists, in its order.
fn the_listing_names_the_walks_spool(world: &World, said: &BTreeMap<String, String>) {
    let listed: Vec<&String> = said
        .iter()
        .filter(|(key, _)| key.starts_with("spools.") && key.split('.').nth(2) == Some("id"))
        .map(|(_, id)| id)
        .collect();
    let lines = said
        .keys()
        .filter(|key| key.starts_with("at_a_glance."))
        .count();
    assert_eq!(
        lines,
        listed.len(),
        "the listing carries a line for other than every spool it lists: {said:#?}"
    );
    let at = listed
        .iter()
        .position(|id| **id == world.spool_id())
        .unwrap_or_else(|| panic!("the listing does not carry the walk's spool: {said:#?}"));
    assert!(
        at_line(said, at).starts_with(&format!("{} | PLA |", crate::world::WALK_SPOOL)),
        "the walk's spool's line is not its own: {said:#?}"
    );
}

/// One line of a listing's `at_a_glance`, by its place.
fn at_line(said: &BTreeMap<String, String>, index: usize) -> String {
    said.iter()
        .find(|(key, _)| {
            key.strip_prefix("at_a_glance.")
                .and_then(|place| place.parse::<usize>().ok())
                == Some(index)
        })
        .map(|(_, line)| line.clone())
        .unwrap_or_default()
}

/// The printer history narrowed to the walk's spool's registration, before a
/// cursor minted after it, answers exactly that one event.
fn the_history_answers_the_walks_registration(world: &World, said: &BTreeMap<String, String>) {
    assert_eq!(at(said, "events.0.kind"), "spool_registered", "{said:#?}");
    assert_eq!(
        at(said, "events.0.payload.spool.id"),
        world.spool_id(),
        "{said:#?}"
    );
    assert!(
        !said.keys().any(|key| key.starts_with("events.1.")) && !said.contains_key("next"),
        "the history answered more than the walk's spool was registered: {said:#?}"
    );
}

/// The event one spool command writes, by the command.
fn event_of(command: &str) -> &'static str {
    match command {
        "register-spool" => "spool_registered",
        "load-spool" => "spool_loaded",
        "unload-spool" => "spool_unloaded",
        "adjust-spool" => "spool_adjusted",
        "retire-spool" => "spool_retired",
        other => panic!("`{other}` is no spool command"),
    }
}

/// A spool command was carried out: the spool read back holds what its caller
/// gave, and the printer's history carries the event, with the caller's reason
/// and the operator as its actor.
fn the_ledger_carried_it_out(world: &World, one: &Driven, said: &BTreeMap<String, String>) {
    let spool = at(said, "spool.id");
    let read = running::read(world, &["spool", "--spool-id", &spool]);
    let held = |field: &str| read.pointer(&format!("/spool/{field}")).cloned();
    let number = |field: &str| {
        one.given(field)
            .map(|text| as_sent(ValueKind::Number, &text))
    };
    match one.command.name.as_str() {
        "register-spool" => {
            for field in ["name", "material", "color"] {
                assert_eq!(
                    held(field),
                    one.given(field).map(Value::String),
                    "`register-spool` registered `{field}` other than its caller gave: {read}"
                );
            }
            for field in [
                "diameter_mm",
                "density_g_cm3",
                "initial_g",
                "remaining_g",
                "tare_g",
            ] {
                assert_eq!(
                    held(field),
                    number(field),
                    "`register-spool` registered `{field}` other than its caller gave: {read}"
                );
            }
        }
        "load-spool" => assert_eq!(
            read.pointer("/spool/lifecycle/tool").cloned(),
            one.given("tool")
                .map(|tool| as_sent(ValueKind::Integer, &tool)),
            "`load-spool` did not put the spool on the tool its caller named: {read}"
        ),
        "unload-spool" => assert_eq!(
            held("lifecycle"),
            Some(printobserver_types::serde_json::json!({ "state": "shelved" })),
            "`unload-spool` left the spool on its tool: {read}"
        ),
        "adjust-spool" => {
            let expected = match (one.given("remaining_g"), one.given("gross_g")) {
                (Some(remaining), _) => remaining.parse::<f64>().expect("a figure"),
                (None, Some(gross)) => {
                    gross.parse::<f64>().expect("a figure") - crate::world::SPOOL_TARE_G
                }
                (None, None) => panic!("an adjustment the walk drives gives one figure"),
            };
            assert_eq!(
                held("remaining_g").and_then(|value| value.as_f64()),
                Some(expected),
                "`adjust-spool` left the spool holding other than its caller's figure: {read}"
            );
        }
        _ => assert!(
            read.pointer("/spool/lifecycle/state")
                == Some(&printobserver_types::serde_json::json!("retired")),
            "`retire-spool` left the spool unretired: {read}"
        ),
    }
    let kind = event_of(&one.command.name);
    let history = running::read(
        world,
        &[
            "printer-history",
            "--spool-id",
            &spool,
            "--kinds",
            kind,
            "--limit",
            "1",
        ],
    );
    let event = history
        .pointer("/events/0")
        .unwrap_or_else(|| panic!("`{}` left no `{kind}`: {history}", one.command.name));
    assert_eq!(
        event.pointer("/payload/reason").and_then(Value::as_str),
        Some(walk::reason_of(&one.command.name).as_str()),
        "`{}` wrote its event with a reason its caller did not give: {event}",
        one.command.name
    );
    assert_eq!(
        event.pointer("/payload/actor"),
        Some(&Value::String("operator".to_owned())),
        "`{}` wrote its event as somebody other than its caller: {event}",
        one.command.name
    );
}

/// A heater one command adjusts, and where the machine reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct Heater {
    /// The command that adjusts it.
    pub command: &'static str,
    /// The adjustable the record names it by.
    pub adjustable: &'static str,
    /// Where a status read carries what the machine is holding.
    pub at: &'static str,
    /// The further arguments naming it, for a command that names one.
    pub also: &'static [&'static str],
    /// A temperature distinct from the one the walk asks for, and inside the
    /// envelope, for a journey to start from.
    pub distinct: f64,
}

/// The two adjustments the machine reports a value for.
///
/// The other three are not here and that is the machine's own limitation
/// rather than a gap: `OctoPrint` reports no applied feedrate factor, no
/// applied flowrate factor and no fan setting, and no endpoint of it does.
pub const HEATERS: [Heater; 2] = [
    Heater {
        command: "set-tool-target-c",
        adjustable: "tool_target:0",
        at: "/printer/tools/0/target_c/value",
        also: &["--tool", "0"],
        distinct: 199.0,
    },
    Heater {
        command: "set-bed-target-c",
        adjustable: "bed_target",
        at: "/printer/bed/target_c/value",
        also: &[],
        distinct: 49.0,
    },
];

/// The heater one command adjusts, for a command that adjusts one.
#[must_use]
pub fn heater_of(command: &str) -> Option<&'static Heater> {
    HEATERS.iter().find(|heater| heater.command == command)
}

/// Put the machine on a temperature the command about to run is not about.
///
/// So that the value the caller asks for is one the machine can only be
/// reporting because the command put it there: a machine already holding it
/// would let a command that did nothing pass.
pub fn starting_from_somewhere_else(world: &World, command: &str) {
    if let Some(heater) = heater_of(command) {
        world.machine_holds(heater.command, heater.also, heater.at, heater.distinct);
    }
}

/// The widest feedrate the manifest each command drives allows.
///
/// Named here because a complete comparison needs the whole manifest rather
/// than a field of it, and the walk builds it from these two numbers.
pub const MANIFEST_SET_FEEDRATE: f64 = 1.4;

/// The same, for the manifest a start attaches.
const START_PRINT_FEEDRATE: f64 = 1.3;

/// The state each action leaves the machine reporting, for the actions that
/// move one.
///
/// The other three ask the machine for nothing that changes what it is doing —
/// an adjustment changes a value rather than a state, and an acknowledgement
/// with no stop asks for nothing at all — so what they are confirmed by is
/// below rather than here.
fn state_after(command: &str) -> Option<Reports> {
    match command {
        "pause" => Some(Reports::Paused),
        "resume" | "start-print" => Some(Reports::Printing),
        "cancel" => Some(Reports::Operational),
        _ => None,
    }
}

/// A look is written into this print's history and carries the frame this
/// world's camera answered, at a path whose bytes are that frame.
fn the_look_took_this_worlds_frame(world: &World, said: &BTreeMap<String, String>) {
    use sha2::{Digest as _, Sha256};

    assert_eq!(at(said, "event.kind"), "camera_look", "{said:#?}");
    assert_eq!(at(said, "event.print_id"), world.print_id(), "{said:#?}");
    let digest = format!("{:x}", Sha256::digest(crate::world::FRAME_BYTES));
    assert_eq!(at(said, "frame.sha256"), digest, "{said:#?}");
    assert_eq!(at(said, "event.image.sha256"), digest, "{said:#?}");
    let bytes = std::fs::read(at(said, "image_path")).expect("the frame's path opens");
    assert_eq!(
        bytes,
        crate::world::FRAME_BYTES,
        "the frame's path holds other bytes"
    );
    assert!(
        world
            .camera
            .received()
            .iter()
            .any(|head| head.starts_with(&format!("GET {} ", crate::world::FRAME_PATH))),
        "the frame was not fetched from this world's camera"
    );
}

/// The events a history read answers belong to the print it named, and there
/// are no more of them than it asked for.
fn the_history_it_answers_is_this_prints(world: &World, said: &BTreeMap<String, String>) {
    let limit: usize = 7;
    let mut seen = 0;
    for index in 0..=limit {
        let Some(print) = said.get(&format!("events.{index}.print_id")) else {
            continue;
        };
        assert_eq!(
            print,
            &world.print_id(),
            "a history read answered an event belonging to another print"
        );
        seen += 1;
    }
    assert!(
        seen > 0 && seen <= limit,
        "a history read asked for at most {limit} events and answered {seen}"
    );
}

/// An events read scoped to this world's print answers only its events and the
/// printer's, of the one kind it asked for, a cursor, and the print as open.
fn the_events_it_answers_are_this_prints_of_its_kind(
    world: &World,
    said: &BTreeMap<String, String>,
) {
    for (key, value) in said {
        let mut place = key.split('.');
        if place.next() != Some("events") {
            continue;
        }
        match place.nth(1) {
            Some("print_id") => assert_eq!(
                value,
                &world.print_id(),
                "an events read answered another print's event: {said:#?}"
            ),
            Some("kind") => assert_eq!(value, walk::EVENTS_KIND, "{said:#?}"),
            _ => {}
        }
    }
    assert!(
        said.contains_key("cursor"),
        "an events read answered no cursor: {said:#?}"
    );
    assert_eq!(
        said.get("print_ended").map(String::as_str),
        Some("null"),
        "an events read about an open print answered it as ended: {said:#?}"
    );
}

/// The manifest **this invocation** answered is the whole of the expected one.
///
/// Read out of the invocation's own parsed output rather than out of a second
/// read, so the assertion is about the point of the cross-product that was
/// driven; and compared whole rather than by its profile, because a write that
/// carried the file name, the material, the nozzle and the ranges and stored
/// one of them would satisfy a comparison of one field and lose the rest.
pub fn this_answer_carries_the_manifest(
    command: &str,
    said: &BTreeMap<String, String>,
    written: &Value,
) {
    let expected: BTreeMap<String, String> =
        printobserver::render::fields(&printobserver_types::serde_json::json!({
            "manifest": written
        }))
        .into_iter()
        .collect();
    let carried: BTreeMap<String, String> = said
        .iter()
        .filter(|(at, _)| at.split('.').next() == Some("manifest"))
        .map(|(at, value)| (at.clone(), value.clone()))
        .collect();
    assert_eq!(
        carried, expected,
        "`{command}` answered a manifest other than the whole of the one that was written"
    );
}

/// The manifest a read answers is the whole of the one that was written.
///
/// Compared whole rather than by its profile: a write that carried the file
/// name, the material, the nozzle and the ranges and stored one of them would
/// satisfy a comparison of one field and lose the rest.
fn the_manifest_it_answers_is_the_one_that_was_written(world: &World, written: &Value) {
    let read = running::read(world, &["manifest-get", "--print-id", &world.print_id()]);
    assert_eq!(
        read.get("manifest"),
        Some(written),
        "the manifest read back is not the one that was written"
    );
}

/// The action a command asked for was carried out, and carried its own values.
///
/// Three things rather than one. The request in the history carries the
/// caller's reason and every value they gave — which is what a substituted
/// value fails. `ActionExecuted` against that same action is the record the
/// printer port taking it writes, and nothing else writes. And where the action
/// moves the machine, the machine is waited for and asked nothing: a state it
/// never reaches is a command that did not produce it.
fn the_action_was_carried_out(world: &World, one: &Driven, said: &BTreeMap<String, String>) {
    let action_id = at(said, "record.id");
    // A close is about a record of its own rather than the world's print.
    let print = if one.command.name == "close-print" {
        one.text("print_id")
    } else {
        world.print_id()
    };
    let read = running::read(world, &["history", "--print-id", &print, "--limit", "40"]);
    the_request_in_the_history_carries_the_callers_values(one, &read, &action_id);
    assert!(
        the_history_carries(&read, "action_executed", &action_id),
        "`{}` left a request in the history and no record of it reaching the machine: {read}",
        one.command.name
    );
    if let Some(state) = state_after(&one.command.name) {
        world.settles_at(state, &one.command.name);
    }
    if one.command.name == "start-print" {
        the_manifest_it_answers_is_the_one_that_was_written(
            world,
            &walk::manifest_of("start-print", START_PRINT_FEEDRATE, &world.printable_file()),
        );
    }
    if adjusted_value(one).is_some() {
        the_intervention_this_invocation_opened_is_the_one_in_force(world, one, said);
        the_machine_holds_what_this_invocation_asked_for(world, one);
    }
    if one.command.name == "close-print" {
        the_record_it_closed_is_ended(world, one, &read);
    }
}

/// A close ended the record it was about with its caller's outcome and
/// reason: the record read back carries an end, and its history one
/// `print_ended` saying how and why.
fn the_record_it_closed_is_ended(world: &World, one: &Driven, history: &Value) {
    let print = one.text("print_id");
    let closed = format!("closed by the operator: {}", walk::reason_of("close-print"));
    let read = running::read(world, &["status", "--print-id", &print]);
    assert!(
        read.pointer("/print/ended_at").is_some(),
        "`close-print` left the record open: {read}"
    );
    assert_eq!(
        read.pointer("/print/end_reason").and_then(Value::as_str),
        Some(closed.as_str()),
        "`close-print` ended the record for a reason its caller did not give: {read}"
    );
    let ended: Vec<&Value> = history
        .get("events")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|event| event.get("kind").and_then(Value::as_str) == Some("print_ended"))
        .collect();
    assert_eq!(
        ended.len(),
        1,
        "`close-print` did not end the record once: {history}"
    );
    assert_eq!(
        ended[0].pointer("/payload/outcome"),
        Some(&Value::String(one.text("outcome"))),
        "`close-print` ended the record with an outcome its caller did not give: {history}"
    );
    assert_eq!(
        ended[0].pointer("/payload/reason").and_then(Value::as_str),
        Some(closed.as_str()),
        "`close-print` ended the record for a reason its caller did not give: {history}"
    );
}

/// The bounded intervention **this invocation** opened is the one in force,
/// and it changed what this command is about to the value its caller gave.
///
/// Matched by the identifier this invocation's own answer carried rather than
/// by the value alone: an earlier intervention on the same adjustable carries
/// the same value, so a value-only match is satisfied by a stale one and says
/// nothing about the invocation that was driven. `journeys/tainting.rs` drives
/// exactly that.
fn the_intervention_this_invocation_opened_is_the_one_in_force(
    world: &World,
    one: &Driven,
    said: &BTreeMap<String, String>,
) {
    let opened = at(said, "intervention.id");
    let applied = adjusted_value(one).expect("an adjustment applies a value");
    let read = running::read(world, &["status", "--print-id", &world.print_id()]);
    let held = read
        .get("interventions")
        .and_then(Value::as_array)
        .and_then(|held| {
            held.iter()
                .find(|found| found.get("id").and_then(Value::as_str) == Some(opened.as_str()))
        })
        .unwrap_or_else(|| {
            panic!(
                "`{}` opened intervention {opened} and it is not the one in force: {read}",
                one.command.name
            )
        });
    assert_eq!(
        held.get("adjustable").and_then(Value::as_str),
        Some(adjustable_of(one).as_str()),
        "`{}` opened an intervention over something else: {held}",
        one.command.name
    );
    assert_eq!(
        held.get("applied_value"),
        Some(&applied),
        "`{}` opened an intervention carrying a value its caller did not give: {held}",
        one.command.name
    );
}

/// The machine holds the temperature this invocation asked for.
///
/// Only the two the machine reports a value for, and each started from a
/// temperature the command is not about — so a machine that took the action
/// and did nothing is still holding that other value and fails here.
fn the_machine_holds_what_this_invocation_asked_for(world: &World, one: &Driven) {
    let Some(heater) = heater_of(&one.command.name) else {
        return;
    };
    let asked: f64 = one
        .text("target_c")
        .parse()
        .expect("a temperature is a number");
    assert!(
        (asked - heater.distinct).abs() > f64::EPSILON,
        "`{}` asks for the very temperature this journey starts it from, so a machine that \
         did nothing would pass",
        one.command.name
    );
    for _ in 0..HOLDING_POLLS {
        if world.reported_target(heater.at) == Some(asked) {
            return;
        }
        std::thread::sleep(HOLDING_PAUSE);
    }
    panic!(
        "`{}` asked for {asked} and the machine is reporting {:?} at `{}`",
        one.command.name,
        world.reported_target(heater.at),
        heater.at
    );
}

/// How many times a journey looks for a temperature before it gives up.
///
/// A machine takes a target when it gets to it rather than when it is asked: a
/// printer part-way through a ten-second dwell acknowledges the temperature
/// when the dwell ends, so this is the same window the world settles a state
/// in rather than a guess at how fast a socket answers. It is what a **failing**
/// run costs and nothing else — a machine that took the target reports it on
/// the first look.
const HOLDING_POLLS: usize = 40;

/// How long it waits between looking.
const HOLDING_PAUSE: core::time::Duration = core::time::Duration::from_millis(500);

/// The adjustable one command is about, as the record names it.
fn adjustable_of(one: &Driven) -> String {
    match one.command.name.as_str() {
        "set-feedrate-factor" => "feedrate".to_owned(),
        "set-flowrate-factor" => "flowrate".to_owned(),
        "set-fan-percent" => "fan".to_owned(),
        "set-chamber-fan" => "chamber_fan".to_owned(),
        "set-bed-target-c" => "bed_target".to_owned(),
        // The tool the caller named, rather than a tool this journey assumes.
        "set-tool-target-c" => format!("tool_target:{}", one.text("tool")),
        other => panic!("`{other}` adjusts nothing"),
    }
}

/// The request the history carries for one action, with the caller's own
/// reason and every value they gave.
fn the_request_in_the_history_carries_the_callers_values(
    one: &Driven,
    read: &Value,
    action_id: &str,
) {
    let asked = requested_action(read, action_id).unwrap_or_else(|| {
        panic!(
            "`{}` left no request in the print's own history: {read}",
            one.command.name
        )
    });
    assert_eq!(
        asked.get("reason").and_then(Value::as_str),
        Some(walk::reason_of(&one.command.name).as_str()),
        "`{}` asked for something carrying a reason its caller did not give: {asked}",
        one.command.name
    );
    for field in &one.command.fields {
        if field.parameter.located != Located::Body || field.parameter.name == "actor" {
            continue;
        }
        let name = &field.parameter.name;
        assert_eq!(
            asked.get(name),
            Some(&as_sent(field.parameter.kind, &one.text(name))),
            "`{}` asked for `{name}` other than the value its caller gave: {asked}",
            one.command.name
        );
    }
}

/// The value one adjustment applies, for a command that applies one.
fn adjusted_value(one: &Driven) -> Option<Value> {
    one.command
        .fields
        .iter()
        .find(|field| {
            matches!(
                field.parameter.name.as_str(),
                "factor" | "target_c" | "percent"
            )
        })
        .map(|field| as_sent(field.parameter.kind, &one.text(&field.parameter.name)))
}

/// The action one request in the history asked for, by its own identifier.
fn requested_action(read: &Value, action_id: &str) -> Option<Value> {
    one_event(read, "action_requested", action_id)?
        .pointer("/payload/action")
        .cloned()
}

/// Whether the history carries one kind of event about one action.
fn the_history_carries(read: &Value, kind: &str, action_id: &str) -> bool {
    one_event(read, kind, action_id).is_some()
}

/// One event of one kind about one action.
fn one_event(read: &Value, kind: &str, action_id: &str) -> Option<Value> {
    read.get("events")?
        .as_array()?
        .iter()
        .find(|event| {
            event.get("kind").and_then(Value::as_str) == Some(kind)
                && event.pointer("/payload/action_id").and_then(Value::as_str) == Some(action_id)
        })
        .cloned()
}
