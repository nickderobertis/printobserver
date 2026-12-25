//! What this server answers when something under it has failed.
//!
//! A caller that cannot tell "you asked for a print that does not exist" from
//! "the disk is full" cannot act on either: the first is a request to change
//! and the second is a machine to go and look at. So every read and every
//! mutating operation is driven against a store that has failed, and each is
//! asserted to answer this server's own failure carrying the store's own words
//! — all but the checks of the supervising harness and of the failure
//! detector's record, which read no store.

use std::sync::Arc;

use printobserver_core::store::Stores;
use printobserver_obico::{ObicoVision, ObicoVisionConfig};
use printobserver_server::operations::{HOLD_SETTING, REPORT_FANS};
use printobserver_server::{Method, OPERATIONS, Ports, Running, Server, ServerConfig, StartError};
use printobserver_types::PrintId;
use printobserver_types::serde_json::{Value, json};
use tempfile::TempDir;

use crate::agent::StandInAgent;
use crate::failing_store::{DETAIL, FailingStore};
use crate::printer::RecordingPrinter;
use crate::world::{document, manifest_write, write};

/// One server over the store given, in a root of its own.
async fn served(root: &std::path::Path, stores: Stores) -> Result<Running, StartError> {
    let path = write(root, &document(root, "http://127.0.0.1:1"));
    let config = ServerConfig::load(&path).expect("the configuration is accepted");
    Server::start_with(
        config,
        Ports {
            printer: RecordingPrinter::printing()
                as Arc<dyn printobserver_printer_api::PrinterPort>,
            stores,
            vision: Arc::new(
                ObicoVision::new(ObicoVisionConfig::default()).expect("the adapter is built"),
            ),
            agent: StandInAgent::new() as Arc<dyn printobserver_supervisor_api::SupervisorPort>,
        },
    )
    .await
}

/// A store that has already failed refuses the start rather than half-starting.
#[tokio::test(flavor = "multi_thread")]
async fn a_store_that_has_already_failed_refuses_the_start() {
    let root = TempDir::new().expect("a journey's own root");

    let started = served(root.path(), FailingStore::from_the_start()).await;

    let Err(refusal) = started else {
        panic!("a server came up over a store it could not read");
    };
    assert!(
        matches!(refusal, StartError::Reconciliation { .. }),
        "the refusal is not about what the store held: {refusal}"
    );
    assert!(
        refusal.to_string().contains(DETAIL),
        "the refusal does not carry the store's own words: {refusal}"
    );
}

/// Every operation answers this server's own failure when the store has failed.
#[tokio::test(flavor = "multi_thread")]
async fn every_operation_answers_this_servers_own_failure_when_the_store_has() {
    let root = TempDir::new().expect("a journey's own root");
    let server = served(root.path(), FailingStore::after_starting())
        .await
        .expect("a store that fails afterwards lets the server start");
    // The credential is presented, so what each operation answers is about the
    // store rather than about who asked.
    let client = crate::world::presenting(crate::world::OPERATOR);
    let print_id = PrintId::new();

    for operation in OPERATIONS {
        let url = format!(
            "http://{}{}",
            server.address(),
            operation
                .full_path()
                .replace("{print_id}", &print_id.to_string())
                .replace(
                    "{image_id}",
                    &printobserver_types::ImageId::new().to_string()
                )
                .replace(
                    "{spool_id}",
                    &printobserver_core::SpoolId::new().to_string()
                )
        );
        let url = match operation.name {
            "preflight" => format!("{url}?file_name=benchy.gcode"),
            "check_camera" => format!("{url}?sheet=smooth-pei&bed_z_mm=30"),
            _ => url,
        };
        let request = match operation.method {
            Method::Get => client.get(&url),
            Method::Post => match (operation.command_kind(), operation.recovery_kind()) {
                (Some(kind), _) => client.post(&url).json(&crate::world::spool_body(kind)),
                (None, Some(kind)) => client.post(&url).json(&crate::world::recovery_body(kind)),
                (None, None) => client.post(&url).json(&match operation.name {
                    HOLD_SETTING => json!({
                        "actor": "operator", "setting": "fan", "held": true,
                        "reason": "a journey is asking",
                    }),
                    REPORT_FANS => json!({
                        "actor": "operator", "read_at": printobserver_types::Timestamp::now(),
                        "filtration_percent": 53.0, "filtration_rpm": 1787.0,
                    }),
                    _ => body(operation.action_kind()),
                }),
            },
            Method::Put => client.put(&url).json(&manifest_write(&manifest())),
        };
        let response = request.send().await.expect("the server answers");
        let status = response.status();
        let answer: Value = response.json().await.expect("the answer is JSON");

        // A check of the supervising harness reads no store and records
        // nothing: it runs the harness's status command and one turn, so a
        // failed store is no failure of its own, and what it answers is the
        // harness's readiness rather than this server's failure. A check of
        // the failure detector's record is the same: it reads `Obico` and
        // opens no record, so what it answers is the detector's readiness.
        if [
            printobserver_server::operations::CHECK_HARNESS,
            printobserver_server::operations::CHECK_DETECTOR,
        ]
        .contains(&operation.name)
        {
            assert_eq!(
                status,
                reqwest::StatusCode::OK,
                "`{}` answered {status} over a store it never reads: {answer}",
                operation.name
            );
            assert!(
                answer["ready"].is_boolean(),
                "`{}` did not answer a readiness: {answer}",
                operation.name
            );
            continue;
        }
        // A report of the chamber's fans is kept in memory alone.
        if operation.name == REPORT_FANS {
            assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
            assert_eq!(answer["filtration_rpm"], json!(1787.0), "{answer}");
            continue;
        }
        assert_eq!(
            status,
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            "`{}` answered {status} for a store that had failed: {answer}",
            operation.name
        );
        assert!(
            answer["error"]
                .as_str()
                .unwrap_or_default()
                .contains(DETAIL),
            "`{}` did not carry the store's own words: {answer}",
            operation.name
        );
    }
    server.stop().await;
}

/// A manifest a write can carry.
fn manifest() -> Value {
    printobserver_types::serde_json::to_value(crate::world::start_manifest())
        .expect("a manifest renders")
}

/// A body one mutating operation takes, carrying whatever that action needs.
fn body(kind: Option<printobserver_core::ActionKind>) -> Value {
    let mut body = json!({ "reason": "a journey is asking", "actor": "operator" });
    let Some(kind) = kind else {
        return body;
    };
    let object = body.as_object_mut().expect("the body is an object");
    match kind {
        printobserver_core::ActionKind::StartPrint => {
            object.insert("file_name".to_owned(), json!("benchy.gcode"));
            object.insert("manifest".to_owned(), manifest());
        }
        printobserver_core::ActionKind::SetFeedrateFactor
        | printobserver_core::ActionKind::SetFlowrateFactor => {
            object.insert("factor".to_owned(), json!(1.0));
        }
        printobserver_core::ActionKind::SetToolTargetC => {
            object.insert("tool".to_owned(), json!(0));
            object.insert("target_c".to_owned(), json!(215.0));
        }
        printobserver_core::ActionKind::SetBedTargetC => {
            object.insert("target_c".to_owned(), json!(60.0));
        }
        printobserver_core::ActionKind::SetFanPercent
        | printobserver_core::ActionKind::SetChamberFan => {
            object.insert("percent".to_owned(), json!(40.0));
        }
        printobserver_core::ActionKind::AcknowledgeFailure => {
            object.insert(
                "event_id".to_owned(),
                json!(printobserver_types::EventId::new()),
            );
            object.insert("disposition".to_owned(), json!("continue"));
        }
        printobserver_core::ActionKind::ClosePrint => {
            object.insert("outcome".to_owned(), json!("interrupted"));
        }
        _ => {}
    }
    body
}

/// A machine reporting something JSON cannot denote is a failure, not a
/// truncated answer.
///
/// The contracts refuse a non-finite reported value on emission rather than
/// letting a serializer write `null` for it, because `null` parses back as a
/// field the source did not report — and a supervision decision taken on "the
/// printer reported nothing" when the printer reported `NaN` is the wrong
/// decision. So the answer is this server's own failure.
#[tokio::test(flavor = "multi_thread")]
async fn a_reading_json_cannot_denote_is_answered_as_a_failure() {
    let world = crate::world::World::open().await;
    let print_id = world.open_print().await;
    world.printer.reporting_nothing_denotable();

    let url = world.operation_url(
        &printobserver_server::operation("status")
            .expect("status is served")
            .full_path(),
        print_id,
    );
    let response = world
        .client
        .get(&url)
        .send()
        .await
        .expect("the server answers");

    assert_eq!(
        response.status(),
        reqwest::StatusCode::INTERNAL_SERVER_ERROR,
        "a reading JSON cannot denote was answered as an ordinary status"
    );
    assert_eq!(
        response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some(printobserver_server::MEDIA_TYPE),
        "the failure was not answered as JSON"
    );
    world.server.stop().await;
}
