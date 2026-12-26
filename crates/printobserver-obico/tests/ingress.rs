//! The real ingress path, driven with what the producer sends.
//!
//! Every journey here posts a body through [`ObicoIngress::receive`] — the path
//! the server's webhook route will call — against a store it reads back
//! through and an image host it controls, and asserts on what the store holds
//! afterwards. Nothing is mocked: the adapter's own HTTP client fetches from a
//! real server on the loopback address, so the bounds it runs under are the
//! ones under test rather than ones a stub agreed to.
//!
//! The committed samples under this crate's own `samples/obico/` are what the
//! producer sends, and this tier is what holds this crate to them. Where a journey needs
//! the snapshot actually fetched it re-points `img_url` at the host the test
//! controls — that one field, and nothing else, because no test can reach the
//! address the committed sample names.

#[path = "support/image_host.rs"]
mod image_host;
#[path = "support/store.rs"]
mod store;

use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use image_host::{Answer, ImageHost, unreachable_url};
use printobserver_core::records::PrinterState;
use printobserver_core::store::{EventStore, HistoryQuery, ImageLookup, ImageStore, PrintStore};
use printobserver_core::{ImageRecord, PrintRecord};
use printobserver_core::{PortFailurePayload, PortFailureSite, system_source};
use printobserver_obico::{
    AccessToken, DEFAULT_FETCH_TIMEOUT, DEFAULT_MAX_IMAGE_BYTES, HANDLED_OVERWRITE, IngressError,
    ObicoApi, ObicoEventType, ObicoFailureAlertPayload, ObicoIngress, ObicoNotificationType,
    ObicoPrinterNotificationPayload, ObicoVision, ObicoVisionConfig, Receipt, obico_source,
};
use printobserver_types::serde_json::{self, Value, json};
use printobserver_types::{EventPayload, EventRecord, RawBytes, Timestamp};
use printobserver_vision_api::{
    Detection, MalformedExternalEventPayload, NormalizedAlert, PrinterSignal, ProviderPrint,
    VisionError, VisionPort as _, WebAddress,
};
use store::{MemoryStore, RefusingStore};

/// Obico's own identifier for the print every committed sample is about.
const SAMPLE_OBICO_PRINT_ID: i64 = 4211;

/// The bytes of a committed sample, exactly as they are on disk.
fn sample_bytes(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("samples")
        .join("obico")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

/// One committed sample, parsed so a journey can vary one field of it.
fn sample(name: &str) -> Value {
    serde_json::from_slice(&sample_bytes(name)).expect("a committed sample is JSON")
}

/// The failure alert the producer sends.
fn failure_alert() -> Value {
    sample("failure-alert.json")
}

/// One body's bytes, as the ingress receives them.
fn body_of(value: &Value) -> RawBytes {
    RawBytes::new(serde_json::to_vec(value).expect("a body serializes"))
}

/// The bounds a journey that is not about a bound runs under.
fn prompt_bounds() -> ObicoVisionConfig {
    ObicoVisionConfig {
        fetch_timeout: Duration::from_secs(2),
        ..ObicoVisionConfig::default()
    }
}

/// The ingress, over one store, under one set of bounds.
fn ingress(store: &Arc<MemoryStore>, config: ObicoVisionConfig) -> ObicoIngress {
    ObicoIngress::new(
        Arc::clone(store) as Arc<dyn PrintStore>,
        Arc::clone(store) as Arc<dyn EventStore>,
        Arc::clone(store) as Arc<dyn ImageStore>,
        config,
    )
    .expect("the ingress builds")
}

/// The failure payload one event carries.
fn failure_payload(event: &EventRecord) -> ObicoFailureAlertPayload {
    event
        .payload_as::<ObicoFailureAlertPayload>()
        .unwrap_or_else(|| panic!("expected a failure alert, found {:?}", event.body))
        .expect("a failure alert is of its own type")
}

/// The notification payload one event carries.
fn notification_payload(event: &EventRecord) -> ObicoPrinterNotificationPayload {
    event
        .payload_as::<ObicoPrinterNotificationPayload>()
        .unwrap_or_else(|| panic!("expected a printer notification, found {:?}", event.body))
        .expect("a printer notification is of its own type")
}

/// Read one print's events back out of the store, newest first.
async fn history_of(store: &MemoryStore, print: &PrintRecord) -> Vec<EventRecord> {
    store
        .history(HistoryQuery {
            print_id: print.id,
            kinds: Vec::new(),
            since: None,
            until: None,
            limit: None,
        })
        .await
        .expect("the store answers a history read")
}

/// The event the store holds for one receipt, read back through the store.
fn stored_event(store: &MemoryStore, receipt: &Receipt) -> EventRecord {
    store
        .events()
        .into_iter()
        .find(|record| record.id == receipt.event.id)
        .expect("the store holds the event the receipt names")
}

/// The image the store holds, and the bytes at the path it names.
async fn stored_image(store: &MemoryStore, record: &ImageRecord) -> (ImageRecord, Vec<u8>) {
    match store.image(record.id).await.expect("the store answers") {
        ImageLookup::Found { record, path } => {
            let bytes = std::fs::read(&path).expect("the image's bytes are where the record says");
            (record, bytes)
        }
        ImageLookup::FileMissing { record } => {
            panic!("the store holds {record:?} with no file behind it")
        }
    }
}

/// The one failure recorded beside an event, read back out of the store.
///
/// It is an event of its own against the same print, so it is found the way
/// any consumer would find it: by reading that print's history.
///
/// A failed snapshot fetch is a port failure and **not** a malformed external
/// event — the alert's body was read perfectly, and only the fetch of the image
/// it pointed at failed — so this reads back the port failures, and asserts that
/// nothing recorded the alert itself as unreadable. An implementation writing
/// the fetch failure down under the malformed kind carrying the alert's bytes
/// fails here rather than passing.
async fn recorded_failure(store: &MemoryStore, receipt: &Receipt) -> PortFailurePayload {
    let print = receipt.print.clone().expect("the alert named a print");
    let history = history_of(store, &print).await;
    assert!(
        !history
            .iter()
            .any(|record| record.body.is::<MalformedExternalEventPayload>()),
        "a fetch failure was recorded as a malformed external event"
    );
    let mut failures: Vec<PortFailurePayload> = history
        .into_iter()
        .filter_map(|record| {
            let payload = record
                .payload_as::<PortFailurePayload>()?
                .expect("a port failure is of its own type");
            assert_eq!(record.source, system_source());
            assert_eq!(record.print_id, Some(print.id));
            assert_eq!(record.raw, None, "the failure invented bytes of its own");
            Some(payload)
        })
        .collect();
    assert_eq!(
        failures.len(),
        1,
        "expected exactly one recorded failure beside the event"
    );
    failures.pop().expect("one recorded failure")
}

/// A small snapshot, of the shape and size a printer's camera produces.
fn snapshot() -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0];
    bytes.extend(std::iter::repeat_n(0x5A_u8, 4_096));
    bytes.extend([0xFF, 0xD9]);
    bytes
}

// --- The failure alert, and the two flags it carries -------------------------

/// Every one of the four flag combinations is read off the body.
///
/// One of the four is the committed sample posted byte for byte, and the other
/// three are it with one or both flags varied. An implementation answering the
/// sample's own flag values whatever arrives fails three of the four, and one
/// recording any source but Obico fails all four.
#[tokio::test]
async fn each_of_the_four_flag_combinations_is_carried_from_the_body() {
    let host = ImageHost::serving(Answer::image(snapshot())).await;
    for (is_warning, print_paused) in [(false, true), (true, true), (false, false), (true, false)] {
        let committed = !is_warning && print_paused;
        let body = if committed {
            RawBytes::new(sample_bytes("failure-alert.json"))
        } else {
            let mut varied = failure_alert();
            varied["event"]["is_warning"] = json!(is_warning);
            varied["event"]["print_paused"] = json!(print_paused);
            varied["img_url"] = json!(host.snapshot_url());
            body_of(&varied)
        };

        let store = Arc::new(MemoryStore::new());
        let receipt = ingress(&store, prompt_bounds())
            .receive(body.clone(), Some("application/json".to_owned()))
            .await
            .expect("the alert is accepted");

        let held = stored_event(&store, &receipt);
        assert_eq!(held.kind(), &ObicoFailureAlertPayload::kind());
        assert_eq!(held.source, obico_source());
        assert_eq!(
            held.raw.as_ref().map(RawBytes::as_slice),
            Some(body.as_slice())
        );
        let payload = failure_payload(&held);
        assert_eq!(
            (payload.is_warning, payload.print_paused),
            (is_warning, print_paused),
            "the flags were not read off the body"
        );
    }
}

/// Each committed sample normalizes to an alert under this adapter's own kind,
/// carrying the provider's print beside the body where the body names one.
///
/// The print is what the supervision domain correlates on, and it is read here
/// off the port's own answer rather than inferred from what the ingress did
/// with it: an adapter that filled the payload and not the correlation would
/// pass every ingress journey while the core opened no print.
#[tokio::test]
async fn each_sample_normalizes_to_its_own_kind_carrying_the_provider_print() {
    let store = Arc::new(MemoryStore::new());
    let vision = ingress(&store, prompt_bounds()).vision().clone();
    let about_a_print = Some(ProviderPrint {
        id: SAMPLE_OBICO_PRINT_ID,
        file_name: Some("benchy.gcode".to_owned()),
        started_at: Some(
            "2026-03-01T12:00:00.500Z"
                .parse()
                .expect("the samples' own start is an instant"),
        ),
    });
    for (name, kind, print) in [
        (
            "failure-alert.json",
            ObicoFailureAlertPayload::kind(),
            about_a_print.clone(),
        ),
        (
            "printer-notification-about-a-print.json",
            ObicoPrinterNotificationPayload::kind(),
            about_a_print,
        ),
        (
            "printer-notification-not-about-a-print.json",
            ObicoPrinterNotificationPayload::kind(),
            None,
        ),
    ] {
        let alert = vision
            .normalize(
                RawBytes::new(sample_bytes(name)),
                Some("application/json".to_owned()),
            )
            .await
            .unwrap_or_else(|error| panic!("{name} normalizes: {error}"));
        assert_eq!(alert.kind(), &kind, "{name}");
        assert_eq!(alert.source, obico_source(), "{name}");
        assert_eq!(alert.print, print, "{name}");
        assert_eq!(
            alert.body.payload["obico_print_id"].as_i64(),
            alert.print.as_ref().map(|held| held.id),
            "{name}: the payload and the correlation disagree about the print"
        );
    }
}

// --- The printer notification, in both of the forms it is sent in ------------

/// The notification about a print names one, and its snapshot is stored.
#[tokio::test]
async fn the_notification_about_a_print_names_it_and_stores_its_snapshot() {
    let host = ImageHost::serving(Answer::image(snapshot())).await;
    let mut body = sample("printer-notification-about-a-print.json");
    body["img_url"] = json!(host.snapshot_url());

    let store = Arc::new(MemoryStore::new());
    let receipt = ingress(&store, ObicoVisionConfig::default())
        .receive(body_of(&body), Some("application/json".to_owned()))
        .await
        .expect("the notification is accepted");

    let held = stored_event(&store, &receipt);
    assert_eq!(held.kind(), &ObicoPrinterNotificationPayload::kind());
    assert_eq!(
        notification_payload(&held).notification_type,
        ObicoNotificationType::Started
    );
    assert!(held.print_id.is_some(), "the event names no print");
    let record = receipt.image.clone().expect("the snapshot was stored");
    let (stored, bytes) = stored_image(&store, &record).await;
    assert_eq!(stored.event_id, held.id);
    assert_eq!(bytes, snapshot());
}

/// The notification about no print names none, and stores no snapshot.
#[tokio::test]
async fn the_notification_about_no_print_names_none_and_stores_no_snapshot() {
    let body = RawBytes::new(sample_bytes("printer-notification-not-about-a-print.json"));

    let store = Arc::new(MemoryStore::new());
    let receipt = ingress(&store, ObicoVisionConfig::default())
        .receive(body.clone(), Some("application/json".to_owned()))
        .await
        .expect("the notification is accepted");

    let held = stored_event(&store, &receipt);
    assert_eq!(held.kind(), &ObicoPrinterNotificationPayload::kind());
    assert_eq!(
        notification_payload(&held).notification_type,
        ObicoNotificationType::HeaterCooled
    );
    assert_eq!(held.print_id, None, "the event names a print");
    assert_eq!(
        held.raw.as_ref().map(RawBytes::as_slice),
        Some(body.as_slice())
    );
    assert!(receipt.image.is_none(), "a snapshot was stored");
    assert!(store.prints().is_empty(), "a print record was opened");
}

// --- The two timestamps, in each of the three states they arrive in ----------

/// One timestamp field, in one of the three states the producer sends it in.
enum State {
    /// A Unix timestamp number.
    Numeric(f64),
    /// The empty string the producer sends when it has no instant.
    Empty,
    /// The field omitted altogether.
    Missing,
}

/// Post one alert whose named timestamp field is in one of the three states.
async fn post_with(field: &str, state: &State) -> (Arc<MemoryStore>, Receipt) {
    let mut body = failure_alert();
    // The other field is left in whatever state the committed sample carries.
    match state {
        State::Numeric(seconds) => body["print"][field] = json!(seconds),
        State::Empty => body["print"][field] = json!(""),
        State::Missing => {
            body["print"]
                .as_object_mut()
                .expect("the print is an object")
                .remove(field);
        }
    }
    body["img_url"] = json!(unreachable_url());
    let store = Arc::new(MemoryStore::new());
    let receipt = ingress(&store, prompt_bounds())
        .receive(body_of(&body), Some("application/json".to_owned()))
        .await
        .expect("the alert is accepted");
    (store, receipt)
}

/// Both fields, in all three states, and none of the six is an epoch date.
#[tokio::test]
async fn both_timestamps_parse_in_each_of_the_three_states() {
    let epoch: Timestamp = "1970-01-01T00:00:00Z".parse().expect("the epoch parses");
    let named: Timestamp = "2026-03-01T12:00:00.5Z"
        .parse()
        .expect("the instant 1772366400.5 names");

    for field in ["started_at", "ended_at"] {
        for (state, expected) in [
            (State::Numeric(1_772_366_400.5), Some(named)),
            (State::Empty, None),
            (State::Missing, None),
        ] {
            let (store, receipt) = post_with(field, &state).await;
            let held = stored_event(&store, &receipt);
            let payload = failure_payload(&held);
            let stored = if field == "started_at" {
                payload.started_at
            } else {
                payload.ended_at
            };
            assert_eq!(stored, expected, "{field} was not stored as it arrived");
            assert_ne!(stored, Some(epoch), "{field} was stored as an epoch date");
        }
    }
}

// --- A body this system cannot read ------------------------------------------

/// Each of the three ways a body cannot be read is recorded, then refused.
#[tokio::test]
async fn a_body_that_cannot_be_read_is_recorded_and_then_refused() {
    let not_well_formed = RawBytes::new(b"{ this is not a body at all".to_vec());

    let mut without_required = failure_alert();
    without_required
        .as_object_mut()
        .expect("the alert is an object")
        .remove("printer")
        .expect("the sample carries a printer");

    let mut wrong_kind = failure_alert();
    wrong_kind["event"]["is_warning"] = json!("yes");

    let mut notification_without_required = sample("printer-notification-about-a-print.json");
    notification_without_required
        .as_object_mut()
        .expect("the notification is an object")
        .remove("printer")
        .expect("the sample carries a printer");

    let mut naming_no_shape = failure_alert();
    naming_no_shape
        .as_object_mut()
        .expect("the alert is an object")
        .remove("event")
        .expect("the sample carries an event");

    let mut naming_no_instant = failure_alert();
    naming_no_instant["print"]["started_at"] = json!(1e30);

    for (what, body) in [
        ("a body that is not well-formed", not_well_formed),
        (
            "a body omitting a required field",
            body_of(&without_required),
        ),
        (
            "a body whose required field is of the wrong kind",
            body_of(&wrong_kind),
        ),
        (
            "a notification omitting a required field",
            body_of(&notification_without_required),
        ),
        ("a body naming no shape at all", body_of(&naming_no_shape)),
        (
            "a body whose timestamp names no instant",
            body_of(&naming_no_instant),
        ),
    ] {
        let store = Arc::new(MemoryStore::new());
        let refusal = ingress(&store, prompt_bounds())
            .receive(body.clone(), Some("application/json".to_owned()))
            .await
            .expect_err(what);

        let IngressError::Refused { refusal, recorded } = refusal else {
            panic!("{what} was not refused as unreadable: {refusal}");
        };
        assert!(
            matches!(refusal, VisionError::Malformed { .. }),
            "{what}: {refusal}"
        );

        let held = store.events();
        assert_eq!(held.len(), 1, "{what} left no single record");
        assert_eq!(held[0].id, recorded.id);
        assert_eq!(held[0].kind(), &MalformedExternalEventPayload::kind());
        assert_eq!(held[0].source, obico_source());
        assert_eq!(held[0].print_id, None);
        assert_eq!(
            held[0].raw.as_ref().map(RawBytes::as_slice),
            Some(body.as_slice()),
            "{what} was not recorded with its own bytes"
        );
    }
}

// --- Correlating an alert to a print -----------------------------------------

/// Post the committed alert against a store, with no reachable snapshot.
async fn post_alert(store: &Arc<MemoryStore>) -> Receipt {
    let mut body = failure_alert();
    body["img_url"] = json!(unreachable_url());
    ingress(store, prompt_bounds())
        .receive(body_of(&body), Some("application/json".to_owned()))
        .await
        .expect("the alert is accepted")
}

/// An id an open print already holds continues that print.
#[tokio::test]
async fn an_alert_for_an_open_print_continues_it() {
    let store = Arc::new(MemoryStore::new());
    let open = store
        .open_print(Some(SAMPLE_OBICO_PRINT_ID), Some("benchy.gcode".to_owned()))
        .await
        .expect("a print opens");

    let receipt = post_alert(&store).await;

    assert_eq!(store.prints().len(), 1, "a second print record was opened");
    assert_eq!(stored_event(&store, &receipt).print_id, Some(open.id));
}

/// An id no print record holds opens one carrying it.
#[tokio::test]
async fn an_alert_for_an_unknown_id_opens_a_print_carrying_it() {
    let store = Arc::new(MemoryStore::new());

    let receipt = post_alert(&store).await;

    let prints = store.prints();
    assert_eq!(prints.len(), 1, "no single print record was opened");
    assert_eq!(prints[0].provider_print_id, Some(SAMPLE_OBICO_PRINT_ID));
    assert_eq!(stored_event(&store, &receipt).print_id, Some(prints[0].id));
}

/// An id an ended print holds is correlated to it, and it stays ended.
#[tokio::test]
async fn an_alert_for_an_ended_print_does_not_reopen_it() {
    let store = Arc::new(MemoryStore::new());
    let open = store
        .open_print(Some(SAMPLE_OBICO_PRINT_ID), Some("benchy.gcode".to_owned()))
        .await
        .expect("a print opens");
    let ended_at: Timestamp = "2026-03-01T12:00:00Z".parse().expect("a fixed instant");
    let ended = store
        .end_print(
            open.id,
            PrinterState::Operational,
            ended_at,
            "the print finished".to_owned(),
        )
        .await
        .expect("the print ends");

    let receipt = post_alert(&store).await;

    let carrying: Vec<PrintRecord> = store
        .prints()
        .into_iter()
        .filter(|record| record.provider_print_id == Some(SAMPLE_OBICO_PRINT_ID))
        .collect();
    assert_eq!(carrying.len(), 1, "a replacement print record was opened");
    assert_eq!(carrying[0].id, ended.id);
    assert_eq!(carrying[0].ended_at, Some(ended_at), "the end moved");
    assert_eq!(carrying[0].state, PrinterState::Operational);
    assert_eq!(
        stored_event(&store, &receipt).print_id,
        Some(ended.id),
        "the event was not correlated to the ended print"
    );
}

// --- Fetching the snapshot ---------------------------------------------------

/// Post the committed alert with its snapshot at one URL.
///
/// Answers the receipt and the bytes that were posted, because every failure
/// journey below asserts the alert's own bytes survived the failed fetch.
async fn post_alert_for(
    store: &Arc<MemoryStore>,
    snapshot_url: String,
    config: ObicoVisionConfig,
) -> (Receipt, RawBytes) {
    let mut alert = failure_alert();
    alert["img_url"] = json!(snapshot_url);
    let body = body_of(&alert);
    let receipt = ingress(store, config)
        .receive(body.clone(), Some("application/json".to_owned()))
        .await
        .expect("the alert is accepted");
    (receipt, body)
}

/// The snapshot is stored during the handling, under the declared defaults.
///
/// The bounds are [`DEFAULT_FETCH_TIMEOUT`] and [`DEFAULT_MAX_IMAGE_BYTES`]
/// themselves, so a timeout no real response can meet or a maximum no real
/// snapshot fits under fails here while leaving every refusal below passing.
#[tokio::test]
async fn the_snapshot_is_stored_during_the_handling_under_the_defaults() {
    let host = ImageHost::serving(Answer::image(snapshot())).await;
    let store = Arc::new(MemoryStore::new());
    let defaults = ObicoVisionConfig::default();
    assert_eq!(defaults.fetch_timeout, DEFAULT_FETCH_TIMEOUT);
    assert_eq!(defaults.max_image_bytes, DEFAULT_MAX_IMAGE_BYTES);

    let (receipt, _) = post_alert_for(&store, host.snapshot_url(), defaults).await;

    // Read the moment the handling returns: nothing below fetches anything.
    let record = receipt
        .image
        .clone()
        .expect("the snapshot was stored during the handling");
    assert!(receipt.image_failure.is_none());
    let (stored, bytes) = stored_image(&store, &record).await;
    assert_eq!(stored.event_id, receipt.event.id);
    assert_eq!(stored.print_id, Some(receipt.print.expect("a print").id));
    assert_eq!(stored.content_type, "image/jpeg");
    assert_eq!(bytes, snapshot());
}

/// Every way the fetch fails leaves the event and the failure written down.
///
/// The event is still stored — its kind, its source and its own bytes intact,
/// because the body was read perfectly — and the failure is read back beside
/// it, naming that event and saying which [`VisionError`] variant refused the
/// fetch in the port's own words.
async fn assert_refused(
    receipt: &Receipt,
    store: &MemoryStore,
    body: &RawBytes,
    expected: &VisionError,
) {
    assert_eq!(receipt.image_failure.as_ref(), Some(expected));
    assert!(receipt.image.is_none(), "a snapshot was stored anyway");

    let held = stored_event(store, receipt);
    assert_eq!(held.kind(), &ObicoFailureAlertPayload::kind());
    assert_eq!(held.source, obico_source());
    assert_eq!(held.image, None, "the event names an image");
    assert_eq!(
        held.raw.as_ref().map(RawBytes::as_slice),
        Some(body.as_slice()),
        "the alert's own bytes did not survive the failed fetch"
    );

    let failure = recorded_failure(store, receipt).await;
    assert_eq!(
        failure.event_id, held.id,
        "the failure does not name the event it was recorded beside"
    );
    assert_eq!(failure.site, PortFailureSite::ImageWrite);
    assert_eq!(
        failure.detail,
        expected.to_string(),
        "the recorded failure does not name the variant that refused"
    );
}

/// A host that answers too late times out, no earlier than the bound by a clock
/// started before the fetch, and the event survives it.
#[tokio::test]
async fn a_snapshot_served_too_late_times_out() {
    const FETCH_TIMEOUT: Duration = Duration::from_millis(250);
    let host = ImageHost::serving(Answer {
        delay: Duration::from_secs(30),
        ..Answer::image(snapshot())
    })
    .await;
    let store = Arc::new(MemoryStore::new());
    let config = ObicoVisionConfig {
        fetch_timeout: FETCH_TIMEOUT,
        ..ObicoVisionConfig::default()
    };

    let started = std::time::Instant::now();
    let (receipt, body) = post_alert_for(&store, host.snapshot_url(), config).await;
    let waited = started.elapsed();

    assert_refused(&receipt, &store, &body, &VisionError::TimedOut).await;
    assert!(
        waited >= FETCH_TIMEOUT,
        "the fetch gave up after {waited:?}, inside its {FETCH_TIMEOUT:?} bound"
    );
}

/// Under the defaults, a host that takes the request and never answers is
/// abandoned at the five-second timeout and no later.
///
/// Time here is the runtime's own paused clock, which moves only to the next
/// timer once nothing is left to run, so how long the client meant to wait is
/// read exactly however loaded the host is.
#[tokio::test(start_paused = true)]
async fn a_silent_host_is_abandoned_at_exactly_the_default_timeout() {
    assert_eq!(DEFAULT_FETCH_TIMEOUT, Duration::from_secs(5));
    let host = ImageHost::serving(Answer {
        delay: Duration::from_secs(3600),
        ..Answer::image(snapshot())
    })
    .await;
    let vision = ObicoVision::new(ObicoVisionConfig::default()).expect("the adapter is built");

    let started = tokio::time::Instant::now();
    let fetched = vision.fetch_image(host.snapshot_url()).await;
    let waited = started.elapsed();

    assert_eq!(fetched.err(), Some(VisionError::TimedOut));
    // The runtime's timers are kept in whole milliseconds, rounded up.
    assert!(
        waited >= DEFAULT_FETCH_TIMEOUT
            && waited <= DEFAULT_FETCH_TIMEOUT + Duration::from_millis(2),
        "the fetch was abandoned {waited:?} after it was made"
    );
}

/// A snapshot over the maximum is refused, whether or not it declares itself.
#[tokio::test]
async fn a_snapshot_over_the_maximum_is_refused() {
    for declare_length in [true, false] {
        let host = ImageHost::serving(Answer {
            declare_length,
            ..Answer::image(snapshot())
        })
        .await;
        let store = Arc::new(MemoryStore::new());
        let config = ObicoVisionConfig {
            max_image_bytes: 100,
            ..prompt_bounds()
        };

        let (receipt, body) = post_alert_for(&store, host.snapshot_url(), config).await;

        assert_refused(
            &receipt,
            &store,
            &body,
            &VisionError::TooLarge { limit: 100 },
        )
        .await;
    }
}

/// A content type that is not an image is refused, naming what arrived.
#[tokio::test]
async fn a_content_type_that_is_not_an_image_is_refused() {
    for (declared, named) in [
        (
            Some("text/plain; charset=utf-8".to_owned()),
            "text/plain; charset=utf-8",
        ),
        (None, ""),
    ] {
        let host = ImageHost::serving(Answer {
            content_type: declared,
            ..Answer::image(snapshot())
        })
        .await;
        let store = Arc::new(MemoryStore::new());

        let (receipt, body) = post_alert_for(&store, host.snapshot_url(), prompt_bounds()).await;

        assert_refused(
            &receipt,
            &store,
            &body,
            &VisionError::UnacceptableContentType {
                content_type: named.to_owned(),
            },
        )
        .await;
    }
}

/// A host nothing is listening on is unreachable, and the event survives it.
///
/// This is the one failure no served response can produce, so it is the one an
/// implementation that handled the three refusals above can still lose.
///
/// Run under the adapter's own default bounds rather than the prompt ones: a
/// Windows host retries a refused connection for about two seconds before it
/// gives up, which the prompt bounds' two-second timeout would report as a
/// host that took too long rather than one nothing listens on.
#[tokio::test]
async fn a_host_nothing_answers_on_is_unreachable() {
    let store = Arc::new(MemoryStore::new());

    let (receipt, body) =
        post_alert_for(&store, unreachable_url(), ObicoVisionConfig::default()).await;

    let failure = receipt
        .image_failure
        .clone()
        .expect("the fetch failed and said so");
    assert!(
        matches!(failure, VisionError::Unreachable { .. }),
        "expected an unreachable host, found {failure}"
    );
    assert_refused(&receipt, &store, &body, &failure).await;
}

/// A host that answers with a status other than success refuses the request,
/// and the refusal carries the status it answered.
#[tokio::test]
async fn a_host_that_refuses_the_request_says_which_status() {
    let host = ImageHost::serving(Answer {
        status: "404 Not Found",
        content_type: None,
        body: Vec::new(),
        delay: Duration::ZERO,
        declare_length: true,
        stalls: false,
    })
    .await;
    let store = Arc::new(MemoryStore::new());

    let (receipt, body) = post_alert_for(&store, host.snapshot_url(), prompt_bounds()).await;

    let failure = receipt
        .image_failure
        .clone()
        .expect("the fetch failed and said so");
    assert!(
        matches!(&failure, VisionError::Status { status: 404, excerpt, .. } if excerpt.is_empty()),
        "expected a 404 refusal, found {failure:?}"
    );
    assert!(!failure.is_server_error(), "a 404 is no server error");
    assert_refused(&receipt, &store, &body, &failure).await;
}

/// A camera server answering a failure is a server error carrying the start
/// of what it said: go2rtc answers a frame it could not take with `500` and
/// the body `exit status 69`.
#[tokio::test]
async fn a_server_error_carries_its_status_and_what_it_said() {
    let mut said = b"exit status 69\n".to_vec();
    said.extend(std::iter::repeat_n(b'x', 4096));
    let host = ImageHost::serving(Answer {
        status: "500 Internal Server Error",
        content_type: Some("text/plain".to_owned()),
        body: said,
        delay: Duration::ZERO,
        declare_length: true,
        stalls: false,
    })
    .await;
    let store = Arc::new(MemoryStore::new());

    let (receipt, body) = post_alert_for(&store, host.snapshot_url(), prompt_bounds()).await;

    let failure = receipt
        .image_failure
        .clone()
        .expect("the fetch failed and said so");
    let VisionError::Status {
        status, excerpt, ..
    } = &failure
    else {
        panic!("expected a refusal carrying its status, found {failure:?}");
    };
    assert_eq!(*status, 500);
    assert!(excerpt.starts_with("exit status 69"), "{excerpt}");
    assert!(
        excerpt.len() <= printobserver_vision_api::STATUS_EXCERPT_MAX_BYTES,
        "the excerpt is {} bytes",
        excerpt.len()
    );
    assert!(failure.is_server_error());
    assert!(failure.to_string().contains("exit status 69"), "{failure}");
    assert_refused(&receipt, &store, &body, &failure).await;
}

/// A refusing answer whose body stalls part way still says its status and
/// what arrived of the body before the client gave up on the rest.
#[tokio::test]
async fn a_refusal_whose_body_stalls_carries_what_arrived() {
    let host = ImageHost::serving(Answer {
        status: "503 Service Unavailable",
        content_type: Some("text/plain".to_owned()),
        body: b"the stream is starting".to_vec(),
        delay: Duration::ZERO,
        declare_length: true,
        stalls: true,
    })
    .await;
    let store = Arc::new(MemoryStore::new());

    let (receipt, body) = post_alert_for(&store, host.snapshot_url(), prompt_bounds()).await;

    let failure = receipt
        .image_failure
        .clone()
        .expect("the fetch failed and said so");
    assert!(
        matches!(&failure, VisionError::Status { status: 503, excerpt, .. }
            if excerpt == "the stream is starting"),
        "expected the 503 with what arrived of its body, found {failure:?}"
    );
    assert!(failure.is_server_error());
    assert_refused(&receipt, &store, &body, &failure).await;
}

/// What a refusing camera said is carried as text on one line and within the
/// excerpt's bound, whatever bytes it was: control characters are spaces, bytes
/// that are not UTF-8 are replaced, and the bound holds after the replacement.
#[tokio::test]
async fn a_refusal_saying_bytes_that_are_not_text_is_carried_as_bounded_text() {
    let mut said = b"exit\tstatus\r\n69 ".to_vec();
    said.extend(std::iter::repeat_n(0xff_u8, 4096));
    let host = ImageHost::serving(Answer {
        status: "500 Internal Server Error",
        content_type: Some("application/octet-stream".to_owned()),
        body: said,
        delay: Duration::ZERO,
        declare_length: true,
        stalls: false,
    })
    .await;
    let store = Arc::new(MemoryStore::new());

    let (receipt, _) = post_alert_for(&store, host.snapshot_url(), prompt_bounds()).await;

    let failure = receipt.image_failure.expect("the fetch failed and said so");
    let VisionError::Status { excerpt, .. } = &failure else {
        panic!("expected a refusal carrying its status, found {failure:?}");
    };
    assert!(
        excerpt.starts_with("exit status  69 \u{fffd}"),
        "{excerpt:?}"
    );
    assert!(
        excerpt.len() <= printobserver_vision_api::STATUS_EXCERPT_MAX_BYTES,
        "the excerpt is {} bytes",
        excerpt.len()
    );
    assert!(!excerpt.chars().any(char::is_control), "{excerpt:?}");
}

/// What a refusing camera said, cut at the excerpt's bound through the middle
/// of a character, keeps every whole character before the cut and drops the
/// part of the one it cut.
#[tokio::test]
async fn a_refusal_cut_inside_a_character_keeps_only_whole_characters() {
    let bound = printobserver_vision_api::STATUS_EXCERPT_MAX_BYTES;
    let mut said = "a".repeat(bound - 1).into_bytes();
    said.extend("é and more after it".as_bytes());
    let host = ImageHost::serving(Answer {
        status: "500 Internal Server Error",
        content_type: Some("text/plain; charset=utf-8".to_owned()),
        body: said,
        delay: Duration::ZERO,
        declare_length: true,
        stalls: false,
    })
    .await;
    let store = Arc::new(MemoryStore::new());

    let (receipt, _) = post_alert_for(&store, host.snapshot_url(), prompt_bounds()).await;

    let failure = receipt.image_failure.expect("the fetch failed and said so");
    let VisionError::Status { excerpt, .. } = &failure else {
        panic!("expected a refusal carrying its status, found {failure:?}");
    };
    assert_eq!(*excerpt, "a".repeat(bound - 1), "{excerpt:?}");
}

/// Every notification the producer sends normalizes to its own spelling.
///
/// The producer's eight types and this system's eight are two vocabularies, and
/// a mapping that agreed on the two the committed samples carry while
/// disagreeing on the rest would pass every journey above.
#[tokio::test]
async fn every_notification_type_normalizes_to_its_own_spelling() {
    for (sent, normalized) in [
        ("PrintStarted", ObicoNotificationType::Started),
        ("PrintDone", ObicoNotificationType::Done),
        ("PrintCancelled", ObicoNotificationType::Cancelled),
        ("PrintPaused", ObicoNotificationType::Paused),
        ("PrintResumed", ObicoNotificationType::Resumed),
        ("FilamentChange", ObicoNotificationType::FilamentChange),
        ("HeaterCooledDown", ObicoNotificationType::HeaterCooled),
        ("HeaterTargetReached", ObicoNotificationType::HeaterTarget),
    ] {
        let mut body = sample("printer-notification-not-about-a-print.json");
        body["event"]["type"] = json!(sent);

        let store = Arc::new(MemoryStore::new());
        let receipt = ingress(&store, prompt_bounds())
            .receive(body_of(&body), Some("application/json".to_owned()))
            .await
            .unwrap_or_else(|error| panic!("{sent} is accepted: {error}"));

        assert_eq!(
            notification_payload(&stored_event(&store, &receipt)).notification_type,
            normalized,
            "{sent} did not normalize to its own spelling"
        );
    }
}

/// A store that can write nothing down refuses the body rather than losing it.
///
/// This is the one answer that says the alert was neither recorded nor
/// accepted, which is what a caller needs in order to retry it.
#[tokio::test]
async fn a_store_that_refuses_the_write_says_nothing_was_written_down() {
    let refusing = Arc::new(RefusingStore);
    let ingress = ObicoIngress::new(
        Arc::clone(&refusing) as Arc<dyn PrintStore>,
        Arc::clone(&refusing) as Arc<dyn EventStore>,
        refusing as Arc<dyn ImageStore>,
        prompt_bounds(),
    )
    .expect("the ingress builds");

    let unreadable = ingress
        .receive(RawBytes::new(b"not a body".to_vec()), None)
        .await
        .expect_err("the store refuses the write");
    assert!(
        matches!(unreadable, IngressError::Store { .. }),
        "expected the store's refusal, found {unreadable}"
    );

    let readable = ingress
        .receive(body_of(&failure_alert()), None)
        .await
        .expect_err("the store refuses the write");
    assert!(
        matches!(readable, IngressError::Store { .. }),
        "expected the store's refusal, found {readable}"
    );

    // The adapter is reachable through the ingress, under the bounds it was
    // built with, so a caller can see what they are.
    assert_eq!(*ingress.vision().config(), prompt_bounds());
}

/// The failure alert carries what the detector did, read off its own flags and
/// its printer; a notification is no detection at all.
#[tokio::test]
async fn the_failure_alert_carries_the_detection_and_a_notification_none() {
    let store = Arc::new(MemoryStore::new());
    let vision = ingress(&store, prompt_bounds()).vision().clone();
    let alert = vision
        .normalize(
            RawBytes::new(sample_bytes("failure-alert.json")),
            Some("application/json".to_owned()),
        )
        .await
        .expect("the sample normalizes");
    assert_eq!(
        alert.detection,
        Some(Detection {
            warning: false,
            paused_the_print: true,
            provider_printer_id: 17,
        })
    );
    let mut warned = failure_alert();
    warned["event"]["is_warning"] = json!(true);
    warned["event"]["print_paused"] = json!(false);
    let warned = vision
        .normalize(body_of(&warned), Some("application/json".to_owned()))
        .await
        .expect("the warning normalizes");
    assert_eq!(
        warned
            .detection
            .map(|seen| (seen.warning, seen.paused_the_print)),
        Some((true, false))
    );
    for name in [
        "printer-notification-about-a-print.json",
        "printer-notification-not-about-a-print.json",
    ] {
        let notification = vision
            .normalize(
                RawBytes::new(sample_bytes(name)),
                Some("application/json".to_owned()),
            )
            .await
            .unwrap_or_else(|error| panic!("{name} normalizes: {error}"));
        assert_eq!(notification.detection, None, "{name}");
    }
}

/// A filament-change notification carries the printer's signal beside its
/// body, so the supervision domain charges the loaded spool for it without
/// reading anything this adapter declares; no other body carries one.
///
/// The spellings walked are read off the producer's own type's schema, so a
/// notification type added there is walked here too.
#[tokio::test]
async fn a_filament_change_notification_carries_the_printer_s_signal() {
    let store = Arc::new(MemoryStore::new());
    let vision = ingress(&store, prompt_bounds()).vision().clone();
    let schema = printobserver_types::contract::schema_of::<ObicoEventType>();
    let spellings: Vec<String> = schema["oneOf"]
        .as_array()
        .expect("the producer's notification types are one of their spellings")
        .iter()
        .map(|variant| variant["const"].as_str().expect("a spelling").to_owned())
        .collect();
    assert_eq!(spellings.len(), 8, "{spellings:?}");
    for sent in &spellings {
        let reported: ObicoEventType =
            serde_json::from_value(json!(sent)).expect("a declared spelling reads");
        let signal =
            (reported == ObicoEventType::FilamentChange).then_some(PrinterSignal::FilamentChange);
        let mut body = sample("printer-notification-about-a-print.json");
        body["event"]["type"] = json!(sent);
        let alert = vision
            .normalize(body_of(&body), Some("application/json".to_owned()))
            .await
            .unwrap_or_else(|error| panic!("{sent} normalizes: {error}"));
        assert_eq!(alert.signal, signal, "{sent} carried the wrong signal");
    }
    let alert = vision
        .normalize(
            RawBytes::new(sample_bytes("failure-alert.json")),
            Some("application/json".to_owned()),
        )
        .await
        .expect("the sample normalizes");
    assert_eq!(alert.signal, None, "a failure alert relays no signal");
}

/// The alert a filament-change notification normalizes to is exactly the one
/// committed beside it, which the supervision domain's own journeys hand to a
/// supervisor: so the chain from the body Obico posts to the spool it charges
/// is one chain, with this test holding the adapter's half of it.
#[tokio::test]
async fn a_filament_change_notification_normalizes_to_the_committed_alert() {
    let store = Arc::new(MemoryStore::new());
    let vision = ingress(&store, prompt_bounds()).vision().clone();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let body = std::fs::read(fixtures.join("filament-change-notification.json"))
        .expect("the posted body is committed");
    let committed: NormalizedAlert = serde_json::from_slice(
        &std::fs::read(fixtures.join("filament-change-alert.json"))
            .expect("the normalized alert is committed"),
    )
    .expect("the committed alert reads");

    let mut alert = vision
        .normalize(RawBytes::new(body), Some("application/json".to_owned()))
        .await
        .expect("the body normalizes");
    alert.received_at = committed.received_at;

    assert_eq!(alert, committed);
    assert_eq!(alert.signal, Some(PrinterSignal::FilamentChange));
}

/// The token a journey configures, which must never be shown.
const ACCESS_TOKEN: &str = "an-obico-token-nobody-may-read";

/// The adapter, able to reach an Obico API at `url`.
fn acknowledging(url: &str) -> ObicoVision {
    ObicoVision::new(prompt_bounds())
        .expect("the adapter builds")
        .with_api(Some(ObicoApi::new(
            WebAddress::new(url).expect("the fake API's address"),
            AccessToken::new(ACCESS_TOKEN).expect("a token"),
        )))
}

/// The detection the committed sample is.
const fn the_samples_detection() -> Detection {
    Detection {
        warning: false,
        paused_the_print: true,
        provider_printer_id: 17,
    }
}

/// A handled detection is acknowledged to Obico's own API for the printer it
/// was about, with the overwrite `FAILED` and the configured bearer token.
#[tokio::test]
async fn a_handled_detection_is_acknowledged_to_obicos_api() {
    let api = ImageHost::serving(Answer {
        content_type: Some("application/json".to_owned()),
        ..Answer::image(b"{}".to_vec())
    })
    .await;
    acknowledging(&format!("{}/", api.base_url()))
        .clear_detection(the_samples_detection())
        .await
        .expect("Obico takes the acknowledgement");
    let received = api.received();
    assert_eq!(received.len(), 1, "{received:?}");
    let head = received[0].to_ascii_lowercase();
    assert!(
        received[0].starts_with(&format!(
            "POST /api/v1/printers/17/acknowledge_alert/?alert_overwrite={HANDLED_OVERWRITE} "
        )),
        "{}",
        received[0]
    );
    assert_eq!(HANDLED_OVERWRITE, "FAILED");
    assert!(
        head.contains(&format!("authorization: bearer {ACCESS_TOKEN}")),
        "{}",
        received[0]
    );
}

/// An acknowledgement Obico refuses says what it answered and where, and
/// nothing it says carries the token.
#[tokio::test]
async fn an_acknowledgement_obico_refuses_names_the_answer_and_never_the_token() {
    let api = ImageHost::serving(Answer {
        status: "403 Forbidden",
        content_type: Some("application/json".to_owned()),
        ..Answer::image(b"{}".to_vec())
    })
    .await;
    let refused = acknowledging(&api.base_url())
        .clear_detection(the_samples_detection())
        .await
        .expect_err("a refused acknowledgement is an error");
    let said = refused.to_string();
    assert!(said.contains("403"), "{said}");
    assert!(said.contains("acknowledge_alert"), "{said}");
    assert!(!said.contains(ACCESS_TOKEN), "{said}");
    assert!(!format!("{refused:?}").contains(ACCESS_TOKEN));

    let unreachable = acknowledging(&unreachable_url())
        .clear_detection(the_samples_detection())
        .await
        .expect_err("an unreachable API is an error");
    assert!(
        !unreachable.to_string().contains(ACCESS_TOKEN),
        "{unreachable}"
    );
}

/// An Obico API that does not answer inside the adapter's bound is a timeout
/// of its own, and nothing it says carries the token.
#[tokio::test]
async fn an_acknowledgement_obico_does_not_answer_in_time_is_a_timeout() {
    let api = ImageHost::serving(Answer {
        content_type: Some("application/json".to_owned()),
        delay: prompt_bounds().fetch_timeout + Duration::from_secs(1),
        ..Answer::image(b"{}".to_vec())
    })
    .await;
    let late = acknowledging(&api.base_url())
        .clear_detection(the_samples_detection())
        .await
        .expect_err("an acknowledgement past the bound is an error");
    assert_eq!(late, VisionError::TimedOut);
    assert!(!late.to_string().contains(ACCESS_TOKEN), "{late}");
    assert_eq!(api.received().len(), 1, "the request did not reach Obico");
}

/// With no Obico API configured, an acknowledgement is refused as not
/// configured, naming what to configure, and nothing is sent anywhere.
#[tokio::test]
async fn with_no_api_configured_an_acknowledgement_says_what_is_missing() {
    let refused = ObicoVision::new(prompt_bounds())
        .expect("the adapter builds")
        .clear_detection(the_samples_detection())
        .await
        .expect_err("nothing configured is an error");
    assert!(
        matches!(&refused, VisionError::NotConfigured { detail } if detail.contains("[obico]")),
        "{refused:?}"
    );
}

/// An acknowledgement asked for off any runtime — as the supervision core's
/// own expiry driver asks for one — still reaches Obico's API.
#[test]
fn an_acknowledgement_asked_for_off_any_runtime_reaches_obico() {
    let hosting = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a runtime for the host");
    let api = hosting.block_on(ImageHost::serving(Answer {
        content_type: Some("application/json".to_owned()),
        ..Answer::image(b"{}".to_vec())
    }));
    let vision = acknowledging(&api.base_url());
    std::thread::spawn(move || {
        printobserver_core::block_on(vision.clear_detection(the_samples_detection()))
    })
    .join()
    .expect("the driver's thread ends")
    .expect("Obico takes the acknowledgement");
    assert_eq!(api.received().len(), 1, "{:?}", api.received());
    drop(hosting);
}
