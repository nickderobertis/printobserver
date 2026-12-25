//! Every operation the declared list names, proven by its own effect.
//!
//! The walk here is over [`OPERATIONS`] rather than over a chosen few, and what
//! it asserts of a mutating operation is four things a status code alone would
//! not reach:
//!
//! 1. An accepted request has **the effect that operation names** — read back
//!    out of the machine's own state where the machine reports it, and out of
//!    what the machine received where it does not. An operation served as a
//!    successful no-op fails here, which is what asserting the effect is for.
//! 2. A request the policy rejects answers **the policy's own rejection** — its
//!    reason, the value asked for and the range allowed where it carries one —
//!    and leaves the machine's state exactly as it was.
//! 3. A request carrying **no reason** is refused, with nothing reaching the
//!    machine and nothing written into the record.
//! 4. An adjustment **applies the optional duration**: the intervention it
//!    opens carries an expiry derived from the duration asked for, and one with
//!    no duration opens no intervention at all.
//!
//! Every operation gets a world of its own, because several of them move the
//! machine into a state the next one is not valid from — cancelling in
//! particular — and a walk whose order was load-bearing would be proving the
//! order rather than the operations.

use printobserver_core::ActionKind;
use printobserver_printer_api::{Adjustable, ChamberFanMode, PrinterState};
use printobserver_types::{serde_json::Value, serde_json::json};

use printobserver_server::{Effect, OPERATIONS, Operation};

use crate::printer::Call;
use crate::world::World;

/// How long a bounded adjustment stands for, in a journey that bounds one.
const DURATION_S: i64 = 120;

/// What one operation asks for, and what asking for it should do.
struct Asked {
    /// A body the policy accepts.
    accepted: Value,
    /// A body the policy rejects, of this operation's own kind.
    rejected: Value,
    /// The state the machine has to be in for the accepted body to be valid.
    from: PrinterState,
    /// What the machine should have been asked once the accepted body is taken,
    /// or `None` for an operation that asks nothing of it.
    call: Option<Call>,
    /// The adjustable this operation changes, when it changes one.
    adjustable: Option<(Adjustable, f64)>,
    /// The action the world the rejected body is sent to withholds from the
    /// operator, when that is what the rejection is: the operator's credential
    /// is the operator, so a rejection of the actor's class is one the
    /// envelope makes of the operator.
    withheld: Option<ActionKind>,
}

/// The base configuration's operator grants, less one action.
fn operator_without(document: &mut toml::Value, withheld: ActionKind) {
    let granted: Vec<toml::Value> = OPERATIONS
        .iter()
        .filter_map(|operation| match operation.effect {
            Effect::Mutating(kind) if kind != withheld => Some(kind),
            _ => None,
        })
        .map(|kind| {
            toml::Value::String(
                printobserver_types::serde_json::to_value(kind)
                    .ok()
                    .and_then(|named| named.as_str().map(str::to_owned))
                    .expect("an action kind is named"),
            )
        })
        .collect();
    crate::world::set(
        document,
        "safety.actions.operator",
        toml::Value::Array(granted),
    );
}

/// One body carrying a reason and an actor, plus whatever else is given.
fn body(actor: &Value, extra: &[(&str, Value)]) -> Value {
    let mut body = json!({ "reason": "a journey is asking", "actor": actor.clone() });
    let object = body.as_object_mut().expect("the body is an object");
    for (name, value) in extra {
        object.insert((*name).to_owned(), value.clone());
    }
    body
}

/// A manifest a start is bounded by.
fn manifest() -> Value {
    printobserver_types::serde_json::to_value(crate::world::start_manifest())
        .expect("a manifest renders")
}

/// What one mutating operation is asked, and what it should do.
///
/// The rejected body is of the operation's own kind: a value outside the
/// effective bounds for an adjustment, and an actor class the envelope does not
/// grant the action to — or a state it is not valid from — for the rest.
fn asked(kind: ActionKind) -> Asked {
    match kind {
        ActionKind::SetFeedrateFactor
        | ActionKind::SetFlowrateFactor
        | ActionKind::SetToolTargetC
        | ActionKind::SetBedTargetC
        | ActionKind::SetFanPercent
        | ActionKind::SetChamberFan => adjustment(kind),
        _ => movement(kind),
    }
}

/// What one operation that moves or stops the machine is asked.
///
/// The rejected body is the operator asking, in a world whose envelope does not
/// grant the operator the action, or — for pausing — a state it is not valid
/// from.
fn movement(kind: ActionKind) -> Asked {
    let operator = json!("operator");
    // What the operator's credential asks for is asked as the operator, so the
    // rejection of the actor's class is the envelope withholding the action
    // from the operator — which `rejects` configures from `withheld`.
    match kind {
        ActionKind::Pause => Asked {
            accepted: body(&operator, &[]),
            // Pausing is not valid from a machine that is not printing.
            rejected: body(&json!("operator"), &[]),
            from: PrinterState::Printing,
            call: Some(Call::Pause),
            adjustable: None,
            withheld: None,
        },
        ActionKind::Resume => Asked {
            accepted: body(&operator, &[]),
            rejected: body(&operator, &[]),
            from: PrinterState::Paused,
            call: Some(Call::Resume),
            adjustable: None,
            withheld: Some(ActionKind::Resume),
        },
        ActionKind::Cancel => Asked {
            accepted: body(&operator, &[]),
            rejected: body(&operator, &[]),
            from: PrinterState::Printing,
            call: Some(Call::Cancel),
            adjustable: None,
            withheld: Some(ActionKind::Cancel),
        },
        ActionKind::StartPrint => Asked {
            accepted: body(
                &operator,
                &[
                    ("file_name", json!("benchy.gcode")),
                    ("manifest", manifest()),
                ],
            ),
            rejected: body(
                &operator,
                &[
                    ("file_name", json!("benchy.gcode")),
                    ("manifest", manifest()),
                ],
            ),
            from: PrinterState::Operational,
            call: Some(Call::Start(
                printobserver_types::FileName::new("benchy.gcode").expect("a file name"),
            )),
            adjustable: None,
            withheld: Some(ActionKind::StartPrint),
        },
        ActionKind::AcknowledgeFailure => Asked {
            accepted: body(
                &operator,
                &[
                    ("event_id", json!(printobserver_types::EventId::new())),
                    ("disposition", json!("stop")),
                ],
            ),
            rejected: body(
                &operator,
                &[
                    ("event_id", json!(printobserver_types::EventId::new())),
                    ("disposition", json!("continue")),
                ],
            ),
            from: PrinterState::Printing,
            // An acknowledgement is written into the record and asks nothing
            // of the machine, `stop` included: stopping a print is cancelling
            // it, which the policy grants on its own.
            call: None,
            adjustable: None,
            withheld: Some(ActionKind::AcknowledgeFailure),
        },
        // With no chamber command read for the print, restoring its chamber
        // sends no target and hands the fans back to the firmware.
        ActionKind::RestoreChamber => Asked {
            accepted: body(&operator, &[]),
            rejected: body(&operator, &[]),
            from: PrinterState::Printing,
            call: Some(Call::ChamberFans(ChamberFanMode::Automatic)),
            adjustable: None,
            withheld: Some(ActionKind::RestoreChamber),
        },
        // A close of a record the machine is not running: it ends the record
        // and asks nothing of the machine.
        ActionKind::ClosePrint => Asked {
            accepted: body(&operator, &[("outcome", json!("interrupted"))]),
            rejected: body(&operator, &[("outcome", json!("interrupted"))]),
            from: PrinterState::Operational,
            call: None,
            adjustable: None,
            withheld: Some(ActionKind::ClosePrint),
        },
        _ => unreachable!("this is an adjustment rather than a movement"),
    }
}

/// What one operation that adjusts a value is asked.
///
/// The rejected body is a value outside the effective bounds, which is the
/// rejection an adjustment's own kind produces.
fn adjustment(kind: ActionKind) -> Asked {
    let operator = json!("operator");
    match kind {
        ActionKind::SetFeedrateFactor => Asked {
            accepted: body(&operator, &[("factor", json!(1.2))]),
            rejected: body(&json!("operator"), &[("factor", json!(9.0))]),
            from: PrinterState::Printing,
            call: Some(Call::Feedrate(1.2)),
            adjustable: Some((Adjustable::Feedrate, 1.2)),
            withheld: None,
        },
        ActionKind::SetFlowrateFactor => Asked {
            accepted: body(&operator, &[("factor", json!(1.05))]),
            rejected: body(&json!("operator"), &[("factor", json!(4.0))]),
            from: PrinterState::Printing,
            call: Some(Call::Flowrate(1.05)),
            adjustable: Some((Adjustable::Flowrate, 1.05)),
            withheld: None,
        },
        ActionKind::SetToolTargetC => Asked {
            accepted: body(&operator, &[("tool", json!(0)), ("target_c", json!(220.0))]),
            rejected: body(
                &json!("operator"),
                &[("tool", json!(0)), ("target_c", json!(900.0))],
            ),
            from: PrinterState::Printing,
            call: Some(Call::ToolTarget(0, 220.0)),
            adjustable: Some((Adjustable::ToolTarget { tool: 0 }, 220.0)),
            withheld: None,
        },
        ActionKind::SetBedTargetC => Asked {
            accepted: body(&operator, &[("target_c", json!(65.0))]),
            rejected: body(&json!("operator"), &[("target_c", json!(400.0))]),
            from: PrinterState::Printing,
            call: Some(Call::BedTarget(65.0)),
            adjustable: Some((Adjustable::BedTarget, 65.0)),
            withheld: None,
        },
        ActionKind::SetFanPercent => Asked {
            accepted: body(&operator, &[("percent", json!(80.0))]),
            rejected: body(&json!("operator"), &[("percent", json!(500.0))]),
            from: PrinterState::Printing,
            call: Some(Call::Fan(80.0)),
            adjustable: Some((Adjustable::Fan, 80.0)),
            withheld: None,
        },
        ActionKind::SetChamberFan => Asked {
            accepted: body(&operator, &[("percent", json!(60.0))]),
            rejected: body(&json!("operator"), &[("percent", json!(150.0))]),
            from: PrinterState::Printing,
            call: Some(Call::ChamberFans(ChamberFanMode::Percent { percent: 60.0 })),
            adjustable: Some((Adjustable::ChamberFan, 60.0)),
            withheld: None,
        },
        _ => unreachable!("this is a movement rather than an adjustment"),
    }
}

/// Every mutating operation has the effect it names, and only when it may.
#[tokio::test(flavor = "multi_thread")]
async fn every_mutating_operation_has_its_own_effect_and_its_own_rejection() {
    let mut walked = Vec::new();
    for operation in OPERATIONS {
        let Effect::Mutating(kind) = operation.effect else {
            continue;
        };
        let plan = asked(kind);

        rejects(&operation, &plan).await;
        accepts(&operation, &plan).await;
        walked.push(operation.name);
    }

    // The declared list holds no mutating operation this walk did not reach.
    let declared: Vec<&str> = OPERATIONS
        .iter()
        .filter(|operation| matches!(operation.effect, Effect::Mutating(_)))
        .map(|operation| operation.name)
        .collect();
    assert_eq!(
        walked, declared,
        "the declared list holds a mutating operation this walk did not reach"
    );
    assert!(
        walked.len() >= 10,
        "this walk reached {} operations, which is not the action vocabulary",
        walked.len()
    );
}

/// Every operation that changes something refuses a request with no reason.
///
/// The walk is over every operation the declared list marks as changing
/// something — the ten of the action vocabulary **and the manifest write**,
/// which replaces the bounds a print runs under. Each is driven twice, with the
/// reason left out and with one that is nothing but whitespace, and what is
/// asserted is not the status: it is that every record this system stores is
/// exactly as it was and the machine was asked nothing.
#[tokio::test(flavor = "multi_thread")]
async fn every_operation_that_changes_something_refuses_a_request_with_no_reason() {
    let mut walked = Vec::new();
    for operation in OPERATIONS {
        if !operation.is_mutating() {
            continue;
        }
        refuses_a_request_with_no_reason(&operation).await;
        walked.push(operation.name);
    }

    let declared: Vec<&str> = OPERATIONS
        .iter()
        .filter(|operation| operation.is_mutating())
        .map(|operation| operation.name)
        .collect();
    assert_eq!(
        walked, declared,
        "the declared list holds an operation that changes something and this walk \
         did not reach"
    );
    assert!(
        walked.contains(&"manifest_set"),
        "the manifest write is a change and this walk did not reach it: {walked:?}"
    );
}

/// A manifest write records what it narrowed, and the print carries it.
///
/// Writing a manifest is not a note about a print: it narrows what any actor
/// may ask for, and a range it asks *wider* than the envelope allows is
/// narrowed to the envelope's and recorded — so that nobody reading the history
/// afterwards has to wonder which bound applied.
#[tokio::test(flavor = "multi_thread")]
async fn a_manifest_write_records_what_it_narrowed() {
    let world = World::open().await;
    let print_id = world.open_print().await;

    let (status, written) = world
        .put(
            &world.operation_url(&path("manifest_set"), print_id),
            &crate::world::manifest_write(&wider_than_the_envelope()),
        )
        .await;

    assert_eq!(status, reqwest::StatusCode::OK, "{written}");
    assert_eq!(
        written["narrowings"][0]["adjustable"],
        json!("feedrate"),
        "a manifest asking wider than the envelope recorded no narrowing: {written}"
    );
    assert_eq!(
        written["narrowings"][0]["applied"]["max"],
        json!(1.5),
        "the narrowing does not carry the range that stands: {written}"
    );

    let (_, read_back) = world
        .get(&world.operation_url(&path("manifest_get"), print_id))
        .await;
    assert_eq!(
        read_back["narrowings"], written["narrowings"],
        "the narrowing was not recorded on the print: {read_back}"
    );
    let (_, status_answer) = world
        .get(&world.operation_url(&path("status"), print_id))
        .await;
    assert_eq!(
        status_answer["print"]["narrowings"], written["narrowings"],
        "the print does not carry what its manifest narrowed: {status_answer}"
    );
    world.server.stop().await;
}

/// A manifest asking for a range the envelope does not allow.
fn wider_than_the_envelope() -> Value {
    let mut manifest = manifest();
    manifest["allowed"] = json!({ "feedrate": { "min": 0.1, "max": 9.0 } });
    manifest
}

/// The accepted body has the effect the operation names.
async fn accepts(operation: &Operation, plan: &Asked) {
    let world = World::open().await;
    world.printer.in_state(plan.from.clone());
    let print_id = world.open_print().await;
    let url = world.operation_url(&operation.full_path(), print_id);

    let (status, answer) = world.post(&url, &plan.accepted).await;

    assert_eq!(
        status,
        reqwest::StatusCode::OK,
        "`{}` was not accepted: {answer}",
        operation.name
    );
    assert_eq!(
        answer["record"]["decision"],
        json!("accepted"),
        "`{}` answered a decision that is not acceptance: {answer}",
        operation.name
    );
    match &plan.call {
        Some(call) => assert!(
            world.printer.calls().contains(call),
            "`{}` was accepted and the machine was never asked {call:?}; it received {:?}",
            operation.name,
            world.printer.calls()
        ),
        None => assert_eq!(
            world.printer.calls(),
            Vec::new(),
            "`{}` asks nothing of the machine, and the machine was asked something",
            operation.name
        ),
    }
    if let Some((adjustable, value)) = plan.adjustable {
        assert_eq!(
            world.printer.value_of(adjustable),
            Some(value),
            "`{}` was accepted and {adjustable} did not move to {value}",
            operation.name
        );
    }
    world.server.stop().await;
}

/// The rejected body answers the policy's own rejection and moves nothing.
async fn rejects(operation: &Operation, plan: &Asked) {
    let withheld = plan.withheld;
    let world = World::configured(
        crate::printer::RecordingPrinter::printing(),
        crate::agent::StandInAgent::new(),
        |document| {
            if let Some(kind) = withheld {
                operator_without(document, kind);
            }
        },
    )
    .await;
    world.printer.in_state(plan.from.clone());
    let print_id = world.open_print().await;
    // Pausing is rejected from a state it is not valid from, which is a
    // rejection of its own kind and needs the machine in that state.
    if operation.name == "pause" {
        world.printer.in_state(PrinterState::Operational);
    }
    let before = world.printer.snapshot();
    world.printer.forget();
    let url = world.operation_url(&operation.full_path(), print_id);

    let (status, answer) = world.post(&url, &plan.rejected).await;

    assert_eq!(
        status,
        reqwest::StatusCode::CONFLICT,
        "`{}` was not rejected: {answer}",
        operation.name
    );
    let rejection = &answer["record"]["decision"]["rejected"];
    assert!(
        !rejection.is_null(),
        "`{}` answered no rejection the caller can act on: {answer}",
        operation.name
    );
    if let Some((adjustable, _)) = plan.adjustable {
        let bounds = &rejection["out_of_bounds"];
        assert_eq!(
            bounds["adjustable"],
            json!(adjustable.to_string()),
            "`{}` was rejected without naming what was out of bounds: {answer}",
            operation.name
        );
        assert!(
            !bounds["requested"].is_null() && !bounds["allowed"].is_null(),
            "`{}` was rejected without the value asked for and the range allowed: {answer}",
            operation.name
        );
    }
    assert_eq!(
        world.printer.snapshot(),
        before,
        "`{}` was rejected and the machine moved anyway",
        operation.name
    );
    assert!(
        world.printer.calls().is_empty(),
        "`{}` was rejected and the machine was asked {:?}",
        operation.name,
        world.printer.calls()
    );
    world.server.stop().await;
}

/// A request carrying no reason reaches neither the machine nor the record.
///
/// Driven with the reason left out and with one that is nothing but
/// whitespace, because a server that trimmed nothing would take the second and
/// write a change whose recorded reason says nothing.
async fn refuses_a_request_with_no_reason(operation: &Operation) {
    for (described, reason) in [
        ("no reason at all", None),
        ("a reason that is only whitespace", Some("   ")),
    ] {
        let world = World::open().await;
        let print_id = world.open_print().await;
        // A manifest already written, so that a refused write is asserted
        // against a record that exists rather than against an absence.
        let (status, _) = world
            .put(
                &world.operation_url(&path("manifest_set"), print_id),
                &crate::world::manifest_write(&manifest()),
            )
            .await;
        assert_eq!(status, reqwest::StatusCode::OK);
        world.printer.forget();
        let before = stored_records(&world, print_id).await;

        let url = world.operation_url(&operation.full_path(), print_id);
        let body = reasonless_body(operation, reason);
        let (status, answer) = match operation.method {
            printobserver_server::Method::Put => world.put(&url, &body).await,
            _ => world.post(&url, &body).await,
        };

        assert_eq!(
            status,
            reqwest::StatusCode::BAD_REQUEST,
            "`{}` took a request carrying {described}: {answer}",
            operation.name
        );
        assert!(
            answer["error"]
                .as_str()
                .unwrap_or_default()
                .contains("reason"),
            "`{}` refused a request carrying {described} without saying so: {answer}",
            operation.name
        );
        assert!(
            world.printer.calls().is_empty(),
            "`{}` carried a request with {described} to the machine: {:?}",
            operation.name,
            world.printer.calls()
        );
        assert_eq!(
            stored_records(&world, print_id).await,
            before,
            "`{}` changed a stored record for a request with {described} that it refused",
            operation.name
        );
        world.server.stop().await;
    }
}

/// Every record this system stores about one print, as a caller reads them.
///
/// The printer's own snapshot is deliberately not among them: it carries the
/// instant it was observed at, so two reads of an unchanged machine differ.
async fn stored_records(world: &World, print_id: printobserver_types::PrintId) -> Value {
    let (_, status) = world
        .get(&world.operation_url(&path("status"), print_id))
        .await;
    let (_, history) = world
        .get(&world.operation_url(&path("history"), print_id))
        .await;
    let (_, manifest) = world
        .get(&world.operation_url(&path("manifest_get"), print_id))
        .await;
    // The spool ledger is the printer's rather than the print's, and a spool
    // command refused for its reason is one that wrote nothing into it either.
    let (_, spools) = world
        .get(&format!(
            "{}?include_retired=true",
            world.operation_url(&path("spools"), print_id)
        ))
        .await;
    let (_, timeline) = world
        .get(&world.operation_url(&path("printer_history"), print_id))
        .await;
    json!({
        "print": status["print"],
        "session": status["session"],
        "interventions": status["interventions"],
        "events": history["events"],
        "manifest": manifest,
        "spools": spools,
        "timeline": timeline,
    })
}

/// The body one mutating operation takes, carrying the reason given — or none.
///
/// The manifest it offers is deliberately *not* the one already stored: it asks
/// for a range the envelope does not allow, so a server that wrote it before
/// ruling on the reason would move both the stored manifest and the print's
/// narrowings, and the record comparison would see it. A body that wrote back
/// what was already there would leave that comparison proving nothing.
fn reasonless_body(operation: &Operation, reason: Option<&str>) -> Value {
    let mut body = match (
        operation.action_kind(),
        operation.command_kind(),
        operation.recovery_kind(),
    ) {
        (Some(kind), _, _) => asked(kind).accepted,
        (None, Some(kind), _) => crate::world::spool_body(kind),
        (None, None, Some(kind)) => crate::world::recovery_body(kind),
        (None, None, None)
            if operation.name == printobserver_server::BED_CLEAR
                || operation.name == printobserver_server::RECHECK_CAMERA =>
        {
            json!({ "actor": "operator", "reason": "the bed is clear" })
        }
        (None, None, None) if operation.name == printobserver_server::HOLD_SETTING => {
            json!({ "actor": "operator", "setting": "fan", "held": true })
        }
        (None, None, None) => crate::world::manifest_write(&wider_than_the_envelope()),
    };
    let object = body.as_object_mut().expect("the body is an object");
    match reason {
        Some(blank) => {
            object.insert("reason".to_owned(), json!(blank));
        }
        None => {
            object.remove("reason");
        }
    }
    body
}

/// Every adjustment applies the duration it is given, and opens nothing without
/// one.
#[tokio::test(flavor = "multi_thread")]
async fn every_adjustment_applies_the_duration_it_is_given() {
    for operation in OPERATIONS {
        let Some(kind) = operation.action_kind() else {
            continue;
        };
        let plan = asked(kind);
        let Some((adjustable, _)) = plan.adjustable else {
            continue;
        };

        let world = World::open().await;
        let print_id = world.open_print().await;
        let url = world.operation_url(&operation.full_path(), print_id);

        let mut bounded = plan.accepted.clone();
        bounded
            .as_object_mut()
            .expect("the body is an object")
            .insert("duration_s".to_owned(), json!(DURATION_S));
        let (status, answer) = world.post(&url, &bounded).await;
        assert_eq!(status, reqwest::StatusCode::OK, "{answer}");

        let intervention = &answer["intervention"];
        assert!(
            !intervention.is_null(),
            "`{}` was given a duration and opened no intervention: {answer}",
            operation.name
        );
        assert_eq!(
            intervention["adjustable"],
            json!(adjustable.to_string()),
            "`{}` opened an intervention about something else: {answer}",
            operation.name
        );
        let applied = instant(&intervention["applied_at"]);
        let expires = instant(&intervention["expires_at"]);
        assert_eq!(
            expires - applied,
            DURATION_S,
            "`{}` opened an intervention whose expiry is not the duration asked for: {answer}",
            operation.name
        );

        let (status, answer) = world.post(&url, &plan.accepted).await;
        assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
        assert!(
            answer["intervention"].is_null(),
            "`{}` was given no duration and opened an intervention anyway: {answer}",
            operation.name
        );
        world.server.stop().await;
    }
}

/// The operations beside the action vocabulary this journey drives.
///
/// `image`, `prints`, `look`, `events` and `check_camera` are five it does not: an image
/// answer is a path, and what that path has to be is `images.rs`'s whole
/// subject; what the listing adopts is `finding.rs`'s; what a look waits for
/// and records is `looking.rs`'s; and what an events read waits for and where
/// its cursor leaves off is `following.rs`'s. The four reads of the spool ledger are `spooling.rs`'s. Together they are compared against the
/// declared set below, so none of them can fall behind it.
const DRIVEN_HERE: [&str; 5] = [
    "status",
    "context",
    "history",
    "manifest_get",
    "manifest_set",
];

/// Every operation beside the action vocabulary is driven by some journey.
#[test]
fn every_operation_beside_the_vocabulary_is_driven_somewhere() {
    let mut covered: Vec<&str> = DRIVEN_HERE.to_vec();
    covered.push("image");
    covered.push("prints");
    covered.push("look");
    covered.push("printer_look");
    covered.push("events");
    // What a camera check answers and what a start under one draws is
    // `camera_checked.rs`'s, whose responder-backed journeys run under the
    // test target's own feature.
    covered.push("check_camera");
    covered.extend(crate::spooling::DRIVEN_THERE);
    covered.extend(crate::bed_clear::DRIVEN_THERE);
    covered.extend(crate::aligning::DRIVEN_THERE);
    covered.extend(crate::checking::DRIVEN_THERE);
    covered.extend(crate::detector::DRIVEN_THERE);
    covered.extend(crate::holding::DRIVEN_THERE);
    covered.extend(crate::chamber::DRIVEN_THERE);
    covered.extend(crate::resume_restoring::DRIVEN_THERE);
    covered.sort_unstable();
    let mut declared: Vec<&str> = printobserver_server::BESIDE_THE_ACTIONS.to_vec();
    declared.sort_unstable();
    assert_eq!(
        covered, declared,
        "an operation beside the action vocabulary is driven by no journey"
    );
}

/// Every read answers the record it names, read back out of the store.
#[tokio::test(flavor = "multi_thread")]
async fn every_read_answers_the_record_it_names() {
    let world = World::open().await;
    let print_id = world.open_print().await;
    let manifest = manifest();

    let (status, written) = world
        .put(
            &world.operation_url(&path("manifest_set"), print_id),
            &crate::world::manifest_write(&manifest),
        )
        .await;
    assert_eq!(status, reqwest::StatusCode::OK, "{written}");

    let (status, read) = world
        .get(&world.operation_url(&path("manifest_get"), print_id))
        .await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(
        read["manifest"], manifest,
        "the manifest read back is not the one written"
    );

    let (status, status_answer) = world
        .get(&world.operation_url(&path("status"), print_id))
        .await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(status_answer["print"]["id"], json!(print_id.to_string()));
    assert_eq!(status_answer["printer"]["connection"], json!("printing"));

    let (status, context) = world
        .get(&world.operation_url(&path("context"), print_id))
        .await;
    assert_eq!(status, reqwest::StatusCode::OK);
    // The context states the manifest's limits as the bounds in force, and
    // the manifest itself nowhere.
    assert_eq!(context["context"].get("manifest"), None, "{context}");
    assert_eq!(
        context["context"]["bounds"]["allowed"]["tool_target:0"],
        manifest["allowed"]["tool_target:0"],
        "the context's bounds are not the manifest's that was written: {context}"
    );

    // One action, so the history has something of this print's own in it.
    let (status, _) = world
        .post(
            &world.operation_url(&path("pause"), print_id),
            &body(&json!("operator"), &[]),
        )
        .await;
    assert_eq!(status, reqwest::StatusCode::OK);

    let (status, history) = world
        .get(&world.operation_url(&path("history"), print_id))
        .await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert!(
        history["events"].is_array(),
        "the history answered no events at all: {history}"
    );

    world.server.stop().await;
}

/// A history read asking for more than the store's own maximum is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_history_read_above_the_stores_maximum_is_refused() {
    let world = World::open().await;
    let print_id = world.open_print().await;
    let url = format!(
        "{}?limit={}",
        world.operation_url(&path("history"), print_id),
        printobserver_core::store::MAX_HISTORY_LIMIT + 1
    );

    let (status, answer) = world.get(&url).await;

    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{answer}");
    world.server.stop().await;
}

/// A read of a print nothing holds is refused naming it.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_of_a_print_nothing_holds_is_refused() {
    let world = World::open().await;
    let absent = printobserver_types::PrintId::new();

    let (status, answer) = world
        .get(&world.operation_url(&path("status"), absent))
        .await;

    assert_eq!(status, reqwest::StatusCode::NOT_FOUND, "{answer}");
    assert!(
        answer["error"]
            .as_str()
            .unwrap_or_default()
            .contains(&absent.to_string()),
        "the refusal does not name the print: {answer}"
    );
    world.server.stop().await;
}

/// One operation's whole path, by its name.
fn path(name: &str) -> String {
    printobserver_server::operation(name)
        .unwrap_or_else(|| panic!("`{name}` is served"))
        .full_path()
}

/// One instant of an answer, as whole seconds after the epoch.
fn instant(value: &Value) -> i64 {
    let text = value.as_str().expect("an instant is a string");
    let parsed: printobserver_types::Timestamp = text.parse().expect("an instant is RFC 3339");
    parsed.as_utc().timestamp()
}

/// A start asked of an idle machine opens a print of its own: the print it was
/// asked against, which that machine shows is over, is closed by the read the
/// start makes first, and the action, its events and its manifest are written
/// against the print the answer names, with no sighting of a job until a read
/// finds it running — and the next listing names that print active. A start the policy refuses, over a machine
/// already running a job, opens nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_opens_its_own_print_and_writes_everything_against_it() {
    const STARTED: &str = "hold.gcode";
    let world = World::open().await;
    let asked_against = world.open_print().await;
    world.printer.in_state(PrinterState::Operational);
    let start = body(
        &json!("operator"),
        &[("file_name", json!(STARTED)), ("manifest", manifest())],
    );

    let (status, answer) = world
        .post(
            &world.operation_url(&path("start_print"), asked_against),
            &start,
        )
        .await;

    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    assert_eq!(answer["record"]["decision"], json!("accepted"), "{answer}");
    let started: printobserver_types::PrintId = answer["record"]["print_id"]
        .as_str()
        .expect("the record names a print")
        .parse()
        .expect("a print identifier");
    assert_ne!(
        started, asked_against,
        "the start took the ended print: {answer}"
    );
    let unseen = world
        .stores
        .prints
        .print(started)
        .await
        .expect("the print reads")
        .expect("the started print is held");
    assert_eq!(
        (unseen.job_started_at, unseen.job_print_time_s),
        (None, None),
        "a print no read has seen running carries a sighting"
    );
    // The machine runs what it was asked to, as `OctoPrint` does by the time
    // its start answers.
    world
        .printer
        .runs_job(STARTED, PrinterState::Printing, Some(4));
    let ended = world
        .get(&world.operation_url(&path("status"), asked_against))
        .await
        .1;
    assert_eq!(
        ended["print"]["end_reason"],
        json!("the print reached Operational"),
        "{ended}"
    );

    let (_, status) = world
        .get(&world.operation_url(&path("status"), started))
        .await;
    let opened = &status["print"];
    assert_eq!(opened["file_name"], json!(STARTED), "{status}");
    assert!(opened.get("ended_at").is_none(), "{status}");
    assert!(opened.get("provider_print_id").is_none(), "{status}");
    assert_eq!(opened["job_print_time_s"], json!(4), "{status}");
    let (_, manifest_read) = world
        .get(&world.operation_url(&path("manifest_get"), started))
        .await;
    assert_eq!(manifest_read["manifest"], manifest(), "{manifest_read}");
    let (_, history) = world
        .get(&world.operation_url(&path("history"), started))
        .await;
    let kinds: Vec<&str> = history["events"]
        .as_array()
        .expect("a history is a list")
        .iter()
        .filter_map(|event| event["kind"].as_str())
        .collect();
    for kind in ["action_requested", "action_executed"] {
        assert!(
            kinds.contains(&kind),
            "no {kind} on the started print: {history}"
        );
    }
    assert!(world.printer.calls().contains(&Call::Start(
        printobserver_types::FileName::new(STARTED).expect("a file name")
    )));

    let (_, listing) = world.get(&world.at("/v1/prints")).await;
    assert_eq!(listing["active"], json!(started.to_string()), "{listing}");
    assert_eq!(
        listing["prints"].as_array().map(Vec::len),
        Some(2),
        "the started job was given a print beside the one its start opened: {listing}"
    );

    // A start refused because the machine is running: nothing is opened.
    let (status, refused) = world
        .post(&world.operation_url(&path("start_print"), started), &start)
        .await;
    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["record"]["print_id"], json!(started.to_string()));
    assert!(
        refused["record"]["decision"]["rejected"].is_object(),
        "{refused}"
    );
    let (_, after) = world.get(&world.at("/v1/prints")).await;
    assert_eq!(after["prints"].as_array().map(Vec::len), Some(2), "{after}");
    world.server.stop().await;
}

/// A start carries the filament-check override through to the action it
/// records when it is asked for, and records none when it is not: the request
/// the start operation declares is the one the server reads.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_records_the_filament_check_override_only_when_asked_for() {
    for overriding in [false, true] {
        let world = World::open().await;
        let asked_against = world.open_print().await;
        world.printer.in_state(PrinterState::Operational);
        let mut extra = vec![("file_name", json!("hold.gcode")), ("manifest", manifest())];
        if overriding {
            extra.push(("override_filament_check", json!(true)));
        }
        let start = body(&json!("operator"), &extra);

        let (status, answer) = world
            .post(
                &world.operation_url(&path("start_print"), asked_against),
                &start,
            )
            .await;

        assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
        let action = &answer["record"]["request"]["action"];
        assert_eq!(action["action"], json!("start_print"), "{answer}");
        assert_eq!(
            action.get("override_filament_check"),
            overriding.then_some(json!(true)).as_ref(),
            "{answer}"
        );
        world.server.stop().await;
    }
}

/// A start the policy refuses, over a machine whose print is over, still makes
/// the read that chooses its print first: the print it was asked against is
/// closed by that read, and the refusal is recorded against a print opened for
/// the file the start names — which the answer names, which carries no sighting
/// of a job, and which the machine was asked nothing for. The next read, finding
/// the machine still idle, closes that print too, and names nothing active.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_start_is_recorded_against_its_own_print_which_the_next_read_closes() {
    const STARTED: &str = "hold.gcode";
    let world = World::configured(
        crate::printer::RecordingPrinter::printing(),
        crate::agent::StandInAgent::new(),
        |document| operator_without(document, ActionKind::StartPrint),
    )
    .await;
    let asked_against = world.open_print().await;
    world.printer.in_state(PrinterState::Operational);
    // This world's envelope grants the operator no start.
    let start = body(
        &json!("operator"),
        &[("file_name", json!(STARTED)), ("manifest", manifest())],
    );

    let (status, refused) = world
        .post(
            &world.operation_url(&path("start_print"), asked_against),
            &start,
        )
        .await;

    assert_eq!(status, reqwest::StatusCode::CONFLICT, "{refused}");
    assert!(
        refused["record"]["decision"]["rejected"]
            .get("actor_may_not_request")
            .is_some(),
        "{refused}"
    );
    let opened: printobserver_types::PrintId = refused["record"]["print_id"]
        .as_str()
        .expect("the record names a print")
        .parse()
        .expect("a print identifier");
    assert_ne!(opened, asked_against, "{refused}");
    assert!(
        !world
            .printer
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Start(_))),
        "a refused start reached the machine"
    );
    let held = world
        .stores
        .prints
        .print(opened)
        .await
        .expect("the print reads")
        .expect("the refused start's print is held");
    assert_eq!(held.file_name.as_deref(), Some(STARTED));
    assert_eq!(held.ended_at, None);
    assert_eq!((held.job_started_at, held.job_print_time_s), (None, None));
    let ended = world
        .stores
        .prints
        .print(asked_against)
        .await
        .expect("the print reads")
        .expect("the asked print is held");
    assert_eq!(
        ended.end_reason.as_deref(),
        Some("the print reached Operational")
    );

    let (_, listing) = world.get(&world.at("/v1/prints")).await;
    assert!(listing.get("active").is_none(), "{listing}");
    let closed = world
        .stores
        .prints
        .print(opened)
        .await
        .expect("the print reads")
        .expect("the refused start's print is held");
    assert_eq!(
        closed.end_reason.as_deref(),
        Some("the print reached Operational"),
        "the idle machine's read left the refused start's print open"
    );
    world.server.stop().await;
}

/// A read made while a start is in flight waits for it — the listing, and a
/// status or a context read of the print the start opened, alike: it finds the
/// job the start began running, rather than finding the machine idle between
/// the two and closing that print. The listing names that print active.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_during_a_start_finds_the_job_it_began_rather_than_closing_its_print() {
    const STARTED: &str = "hold.gcode";
    for read in ["prints", "status", "context"] {
        let world = World::open().await;
        let asked_against = world.open_print().await;
        world.printer.in_state(PrinterState::Operational);
        world
            .printer
            .starts_jobs_after(std::time::Duration::from_millis(500));
        let start = body(
            &json!("operator"),
            &[("file_name", json!(STARTED)), ("manifest", manifest())],
        );
        let url = world.operation_url(&path("start_print"), asked_against);
        let ((status, answer), during) = tokio::join!(world.post(&url, &start), async {
            // Read once the machine has been asked to start, while it is still
            // idle and the start has not answered.
            while !world
                .printer
                .calls()
                .iter()
                .any(|call| matches!(call, Call::Start(_)))
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let read_url = if read == "prints" {
                world.at("/v1/prints")
            } else {
                // The print the start opened, which is open by the time the
                // machine is asked to start.
                let opened = world
                    .stores
                    .prints
                    .open_prints()
                    .await
                    .expect("the open prints read")
                    .into_iter()
                    .find(|print| print.file_name.as_deref() == Some(STARTED))
                    .expect("the start opened a print before asking the machine");
                world.operation_url(&path(read), opened.id)
            };
            world.get(&read_url).await.1
        },);

        assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
        let started: printobserver_types::PrintId = answer["record"]["print_id"]
            .as_str()
            .expect("the record names a print")
            .parse()
            .expect("a print identifier");
        let opened = world
            .stores
            .prints
            .print(started)
            .await
            .expect("the print reads")
            .expect("the started print is held");
        assert_eq!(
            opened.ended_at, None,
            "the {read} read made during the start closed its print: {during}"
        );
        if read == "prints" {
            assert_eq!(
                during["active"],
                json!(started.to_string()),
                "the listing made during the start did not find its job: {during}"
            );
        }
        world.server.stop().await;
    }
}
