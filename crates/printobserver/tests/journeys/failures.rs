//! The three-way failure contract, over the whole client surface.
//!
//! Which command owes which failure is read off the contract rather than off
//! what the finished program happens to make reachable: **every** client
//! command owes the unreachable server and the unconfigured program, because
//! every one of them is a request to a server it has to find and be configured
//! for; and every command carrying an action of the vocabulary owes the policy
//! rejection, because every action reaches the same policy and an action the
//! policy cannot reject is an action that escaped it. Every spool command owes
//! the ledger's own refusal, which says what the ledger would not do and why
//! rather than telling its caller to ask again inside a range.

use printobserver::failure::Exit;
use printobserver_server::Effect;

use crate::machine::Reports;
use crate::traced::Ran;
use crate::walk::{self, Driven};
use crate::world::World;

use super::running;

/// The value each adjustment is refused for asking for, outside its bound.
fn outside_the_bounds(field: &str) -> Option<&'static str> {
    match field {
        "factor" => Some("9.5"),
        // The two temperatures and the fan share a value outside every one of
        // their bounds, which is what makes this a rule rather than a table.
        "target_c" | "percent" => Some("900"),
        _ => None,
    }
}

/// The arguments one command succeeds with.
pub fn succeeding(one: &Driven) -> Vec<String> {
    let mut given = vec![one.command.name.clone()];
    for field in &one.command.fields {
        let Some(value) = one.given(&field.parameter.name) else {
            continue;
        };
        given.push(field.forms[0].option.clone());
        given.push(value);
    }
    given
}

/// The arguments one spool command is refused by the ledger for: a spool with
/// no diameter for a registration, and the spool already retired for every
/// command about one.
pub fn refused_by_the_ledger(world: &World, one: &Driven) -> Vec<String> {
    let mut given = succeeding(one);
    if one.command.name == "register-spool" {
        let at = given
            .iter()
            .position(|word| word == "--diameter-mm")
            .expect("the walk's registration gives a diameter");
        "0".clone_into(&mut given[at + 1]);
    } else {
        let at = given
            .iter()
            .position(|word| word == "--spool-id")
            .expect("every spool command about a spool names it");
        given[at + 1] = world.retired_spool_id();
    }
    given
}

/// The arguments one command is refused by the policy for.
///
/// An adjustment asks for a value outside the range the envelope allows, so the
/// rejection carries the value and the range. Every other action is asked
/// against the print that ended before the walk began, which is the rejection
/// an action with no value to rule on gets from the operator — whose
/// credential every command here is configured with, and who is granted every
/// action.
pub fn rejected(world: &World, one: &Driven) -> Vec<String> {
    if one.operation().command_kind().is_some() {
        return refused_by_the_ledger(world, one);
    }
    // A recovery is refused whatever it asks while a print runs, which is the
    // machine it is asked of: see `rejected_from`.
    if one.operation().recovery_kind().is_some() {
        return succeeding(one);
    }
    let mut given = vec![one.command.name.clone()];
    let mut out_of_bounds = false;
    for field in &one.command.fields {
        let name = &field.parameter.name;
        let value = match outside_the_bounds(name) {
            Some(outside) => {
                out_of_bounds = true;
                outside.to_owned()
            }
            None => one.text(name),
        };
        given.push(field.forms[0].option.clone());
        given.push(value);
    }
    if !out_of_bounds {
        let print = given
            .iter()
            .position(|word| word == "--print-id")
            .expect("every action names the print it is about");
        given[print + 1] = world.ended_print_id();
    }
    given
}

/// What the machine is doing when one command's rejected request is asked.
///
/// The command's own state, except a start: asked while the machine is idle, a
/// start chooses a print of its own rather than the one it names, and would be
/// carried out — so it is asked while the machine is printing, where it is
/// held to the print it names. A recovery is asked while the machine is
/// printing too, which refuses every one of them.
#[must_use]
pub fn rejected_from(one: &Driven) -> Reports {
    if one.command.name == "start-print" || one.operation().recovery_kind().is_some() {
        Reports::Printing
    } else {
        one.reports
    }
}

/// Every client command, driven to each failure the contract says it owes.
pub fn every_command_owes_its_failures(world: &World) {
    for one in walk::walk(world) {
        world.wants(one.reports);
        world.prepare_ledger_for(&one.command.name);
        let one = walk::about_now(&one, world);
        let arguments = succeeding(&one);

        let nothing_there = running::against_nothing(world, &arguments, crate::world::CREDENTIAL);
        said_what_to_do(
            &nothing_there,
            Exit::Unreachable,
            "printobserver server --config",
        );

        let nothing_configured = running::unconfigured(world, &arguments, crate::world::CREDENTIAL);
        said_what_to_do(
            &nothing_configured,
            Exit::Unconfigured,
            "PRINTOBSERVER_SERVER",
        );

        // A supervisor that is there and will not serve a caller configured
        // with no credential is a program configured incompletely, and it says
        // where the credential goes.
        let no_credential = running::without_a_credential(world, &arguments);
        said_what_to_do(
            &no_credential,
            Exit::Unconfigured,
            "PRINTOBSERVER_CREDENTIAL",
        );
        assert!(
            no_credential.err.contains("configured with none")
                && no_credential
                    .err
                    .contains("`credential` in the `[client]` table"),
            "{:?} with no credential was refused without saying where one goes: {}",
            no_credential.arguments,
            no_credential.said()
        );

        if one.operation().action_kind().is_some() || one.operation().effect == Effect::Hold {
            the_policy_refuses_it(world, &one);
        }
        if one.operation().command_kind().is_some() {
            the_ledger_refuses_it(world, &one);
        }
    }
}

/// The ledger refuses this spool command, and the refusal says why in the
/// ledger's own words rather than telling its caller to ask again inside a
/// range.
fn the_ledger_refuses_it(world: &World, one: &Driven) {
    let arguments = refused_by_the_ledger(world, one);
    let mut asked: Vec<&str> = arguments.iter().map(String::as_str).collect();
    asked.push("--json");
    let ran = running::command(world, &asked);

    assert_eq!(
        ran.code,
        Some(i32::from(Exit::Rejected.status())),
        "`{}` was not refused by the ledger: {}",
        one.command.name,
        ran.said()
    );
    let answer: printobserver_types::serde_json::Value =
        printobserver_types::serde_json::from_str(&ran.out)
            .unwrap_or_else(|error| panic!("the refusal is not a document ({error}): {}", ran.out));
    let detail = answer
        .pointer("/decision/rejected/spool_refused/message")
        .and_then(printobserver_types::serde_json::Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "`{}` was refused other than by the ledger: {answer}",
                one.command.name
            )
        });
    assert!(
        ran.err
            .contains("spool ledger refused this command: spool_refused")
            && ran.err.contains(detail),
        "`{}`'s refusal does not carry the ledger's own detail: {}",
        one.command.name,
        ran.said()
    );
    assert!(
        !ran.err.contains("Ask again inside"),
        "`{}`'s refusal tells its caller to ask again inside a range: {}",
        one.command.name,
        ran.said()
    );
}

/// One failure exits with its own status and says what to do next.
fn said_what_to_do(ran: &Ran, exit: Exit, next: &str) {
    assert_eq!(
        ran.code,
        Some(i32::from(exit.status())),
        "{:?} did not exit as `{exit}`: {}",
        ran.arguments,
        ran.said()
    );
    assert!(
        ran.err.contains(next),
        "{:?} was refused without naming a next action: {}",
        ran.arguments,
        ran.said()
    );
    assert!(
        !ran.said().contains("panicked") && !ran.said().contains("os error"),
        "{:?} exposed a raw transport error or panicked: {}",
        ran.arguments,
        ran.said()
    );
}

/// The policy refuses this action, and the refusal says what may be asked for.
fn the_policy_refuses_it(world: &World, one: &Driven) {
    world.wants(rejected_from(one));
    let arguments = rejected(world, one);
    let asked: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let ran = running::command(world, &asked);

    assert_eq!(
        ran.code,
        Some(i32::from(Exit::Rejected.status())),
        "`{}` was not refused by the policy: {}",
        one.command.name,
        ran.said()
    );
    assert!(
        ran.err.contains("policy refused this action"),
        "`{}` was refused without saying the policy refused it: {}",
        one.command.name,
        ran.said()
    );
    let said = ran.said();
    assert!(
        said.contains("out_of_bounds")
            || said.contains("no_active_print")
            || said.contains("print_already_ended"),
        "`{}` was refused without the policy's own reason: {said}",
        one.command.name
    );
    if said.contains("out_of_bounds") {
        assert!(
            said.contains("It was asked for") && said.contains("what is allowed is"),
            "`{}` was refused without the value asked for and the range allowed: {said}",
            one.command.name
        );
    }
}

/// An action the policy accepted and the machine refused is answered as that.
///
/// A different thing from a policy that would not have it: the request was
/// made and the machine would not have it, so what the caller gets is the
/// record, the machine's own words and an exit of its own — rather than a
/// success it did not get, or silence.
///
/// Only a world whose machine is a socket can be told to have a bad day on
/// demand; against a real one the walk asks for what it can do, so this
/// journey answers that world by doing nothing.
pub fn an_action_the_machine_refuses_is_answered_as_that(world: &World) {
    let one = walk::walk(world)
        .into_iter()
        .find(|found| found.command.name == "pause")
        .expect("this walk drives a pause");
    world.wants(one.reports);
    world.prepare_ledger_for(&one.command.name);
    let one = walk::about_now(&one, world);
    if !world.machine_refuses(true) {
        return;
    }
    let arguments = succeeding(&one);
    let asked: Vec<&str> = arguments.iter().map(String::as_str).collect();

    let ran = running::command(world, &asked);
    world.machine_refuses(false);

    assert_eq!(
        ran.code,
        Some(i32::from(Exit::Refused.status())),
        "an action the machine refused was not answered as that: {}",
        ran.said()
    );
    assert!(
        ran.err.contains("the machine refused it"),
        "an action the machine refused was answered without saying so: {}",
        ran.said()
    );
    assert!(
        ran.out.contains("printer_refusal"),
        "an action the machine refused was answered without the record: {}",
        ran.out
    );
}

/// No mutating command runs without a reason, and nothing reaches the server.
pub fn no_mutating_command_runs_without_a_reason(world: &World) {
    for one in walk::walk(world) {
        if !one.operation().is_mutating() {
            continue;
        }
        let mut given = succeeding(&one);
        let at = given
            .iter()
            .position(|word| word == "--reason")
            .expect("every mutating command takes a reason");
        given.drain(at..=at + 1);
        let asked: Vec<&str> = given.iter().map(String::as_str).collect();

        world.proxy.forget();
        let ran = running::command(world, &asked);

        assert_eq!(
            ran.code,
            Some(i32::from(Exit::Usage.status())),
            "`{}` ran with no reason given: {}",
            one.command.name,
            ran.said()
        );
        assert!(
            ran.err.contains("--reason"),
            "`{}` was refused without naming the reason it needs: {}",
            one.command.name,
            ran.said()
        );
        assert_eq!(
            world.proxy.received(),
            Vec::new(),
            "`{}` with no reason reached the server",
            one.command.name
        );
    }
}

/// A recovery the machine itself refuses is answered as the machine's
/// refusal — the `refused` exit, the supervisor's own sentence on standard
/// error, and the answer whose decision is the printer's failure.
pub fn a_recovery_the_machine_refuses_is_answered_as_that(world: &World) {
    world.wants(Reports::Operational);
    if !world.machine_refuses_actions(true) {
        return;
    }
    let ran = running::command(
        world,
        &[
            "recover-cool",
            "--actor",
            "operator",
            "--reason",
            "a recovery the machine will not take",
            "--json",
        ],
    );
    world.machine_refuses_actions(false);

    assert_eq!(
        ran.code,
        Some(i32::from(Exit::Refused.status())),
        "a recovery the machine refused was not answered as that: {}",
        ran.said()
    );
    assert!(
        ran.err.contains("reached the printer, which refused it")
            && ran.err.contains("Look at the printer"),
        "a recovery the machine refused was answered without saying so: {}",
        ran.said()
    );
    assert!(
        ran.out.contains("\"failed\""),
        "a recovery the machine refused was answered without its decision: {}",
        ran.out
    );
}
