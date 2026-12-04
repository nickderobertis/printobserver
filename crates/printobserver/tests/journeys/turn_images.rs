//! The operator opens, through the Rust client, the very image each
//! supervision turn was handed — by the turn, or by the alert it checked —
//! from the watch stream and from history.
//!
//! The supervisor is the one the server command starts, and the turn is run by
//! `support/harness.rs`'s recording stand-in for the configured harness, found
//! on the supervisor's path the way the real program is — which is why this is
//! Unix alone. Each turn writes the whole of its standard input beside its
//! sign-in, and the image `OneHarness` attached to that input is read back out
//! of it: what the turn was handed is read where the harness received it.
//! Two failure alerts, each showing a different picture, prompt two turns; the
//! client then reads each turn's image path out of the answers it parses
//! itself, with the operator's credential and nothing else.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use base64::Engine as _;
use printobserver_sdk::{Actor, AgentAssessmentPayload, Client, EventRecord, TurnCheckImage};
use printobserver_types::serde_json::json;

use crate::harness::{PROMPT, SIGN_IN_STATE, SIGNED_IN};
use crate::harness_turn::HarnessOnPath;
use crate::host::{Answer, Host};
use crate::world::{self, CREDENTIAL, FRAME_BYTES, FRAME_PATH, World};

/// The `Obico` print the world's own print carries, which an alert about it
/// lands on.
const OBICO_PRINT_ID: i64 = 4211;

/// The kind an `Obico` failure alert is written under.
const ALERT_KIND: &str = "obico_failure_alert";

/// How long a turn is waited for once an alert prompted one.
const TURN_BOUND: Duration = Duration::from_secs(120);

/// The world's recorded frame mirrored left to right: a real picture, and a
/// different one.
fn mirrored_frame() -> Vec<u8> {
    let mut decoded = image::load_from_memory(FRAME_BYTES)
        .expect("a frame")
        .to_rgb8();
    image::imageops::flip_horizontal_in_place(&mut decoded);
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
        .encode_image(&decoded)
        .expect("a frame encodes");
    out
}

/// What every turn on `print_id` was handed, by the event it was about: the
/// image attached to its input.
fn handed(directory: &Path, print_id: &str) -> BTreeMap<String, Vec<u8>> {
    let mut by_event = BTreeMap::new();
    for n in 1.. {
        let Ok(input) = std::fs::read_to_string(directory.join(format!("{PROMPT}-{print_id}-{n}")))
        else {
            break;
        };
        // The event is the first compact JSON block, and its identifier its
        // first field.
        let event_id = input
            .lines()
            .find_map(|line| line.strip_prefix("{\"id\":\""))
            .and_then(|rest| rest.split('"').next())
            .unwrap_or_else(|| panic!("turn {n} was shown no event:\n{input}"))
            .to_owned();
        let attached: Vec<&str> = input.split("\"data\":\"").skip(1).collect();
        assert_eq!(
            attached.len(),
            1,
            "turn {n} was handed {} images",
            attached.len()
        );
        let encoded = attached[0]
            .split('"')
            .next()
            .expect("the image's bytes are quoted");
        let image = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("the image's bytes are base64");
        by_event.insert(event_id, image);
    }
    by_event
}

/// Post an alert showing the picture at `url`, and answer the alert once the
/// turn it prompted has answered.
fn alerted(world: &World, url: &str, client: &Client, print_id: &str) -> String {
    let before = alerts(client, print_id);
    let answered = world.post_a_failure_alert_showing(OBICO_PRINT_ID, url);
    assert_eq!(
        answered.split_whitespace().nth(1),
        Some("202"),
        "the ingress did not take the alert: {answered}"
    );
    let deadline = Instant::now() + TURN_BOUND;
    loop {
        let answered: Vec<String> = assessments(client, print_id)
            .iter()
            .filter_map(|record| {
                record
                    .payload_as::<AgentAssessmentPayload>()
                    .and_then(Result::ok)
                    .and_then(|payload| payload.check_image)
                    .map(|shown| shown.event_id)
            })
            .collect();
        if let Some(alert) = alerts(client, print_id)
            .into_iter()
            .find(|alert| !before.contains(alert) && answered.contains(alert))
        {
            return alert;
        }
        assert!(
            Instant::now() < deadline,
            "the alert showing {url} was never answered by a turn"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The failure alerts of one print, as its history holds them.
fn alerts(client: &Client, print_id: &str) -> Vec<String> {
    client
        .history(print_id, Some(1000))
        .unwrap_or_else(|error| panic!("the history could not be read: {error}"))
        .events
        .into_iter()
        .filter(|event| event.kind == ALERT_KIND)
        .map(|event| event.id)
        .collect()
}

/// The turns' assessments of one print, oldest first, as the watch stream
/// answers them to the client.
fn assessments(client: &Client, print_id: &str) -> Vec<EventRecord> {
    client
        .events(
            None,
            Some(print_id.to_owned()),
            Some(vec!["agent_assessment".to_owned()]),
            None,
            None,
            Some(500),
        )
        .unwrap_or_else(|error| panic!("the watch stream could not be read: {error}"))
        .events
}

/// The image one assessment records its turn was handed.
fn shown_on(record: &EventRecord) -> TurnCheckImage {
    record
        .payload_as::<AgentAssessmentPayload>()
        .expect("an assessment")
        .unwrap_or_else(|error| panic!("an assessment the client cannot read: {error}"))
        .check_image
        .unwrap_or_else(|| panic!("a turn handed an image records none: {record:?}"))
}

/// Two alerts showing two different pictures prompt two turns; the client
/// reads, from the watch stream and from history, by turn and by the alert
/// each checked, a path holding exactly the bytes that turn's harness was
/// handed — the first turn's still its own once the second has run.
#[test]
fn each_turns_own_image_is_fetched_through_the_client() {
    let root = tempfile::TempDir::new().expect("a journey's own root");
    let harness = HarnessOnPath::new(root.path());
    // No scheduled check is due while the journey runs: every turn is one an
    // alert of its own prompted.
    let world = World::configured(
        world::STOOD_IN,
        &world::committed_skill(),
        Some(&harness.search_path()),
        |document| document["supervisor"]["observation_interval_s"] = json!(86_400),
    );
    let signed_in = signed_in(&world);
    let other = Host::answering(Answer::image(&mirrored_frame()));
    let client = Client::new(world.proxy.url(), Actor::Operator).with_credential(CREDENTIAL);
    let print_id = world.print_id();

    let first = alerted(&world, &world.camera.url(FRAME_PATH), &client, &print_id);
    let second = alerted(&world, &other.url(FRAME_PATH), &client, &print_id);
    let handed = handed(&signed_in, &print_id);
    let image_of = |event: &str| {
        handed
            .get(event)
            .unwrap_or_else(|| panic!("no turn's harness was handed {event}"))
    };
    assert_ne!(
        image_of(&first),
        image_of(&second),
        "the two turns were handed one image, which proves nothing"
    );

    let watched = assessments(&client, &print_id);
    let history = client
        .history(&print_id, Some(1000))
        .unwrap_or_else(|error| panic!("the history could not be read: {error}"))
        .events;
    let recorded: Vec<&EventRecord> = history
        .iter()
        .filter(|event| event.kind == "agent_assessment")
        .collect();
    for (from, records) in [
        ("the watch stream", watched.iter().collect::<Vec<_>>()),
        ("history", recorded),
    ] {
        for alert in [&first, &second] {
            let shown = records
                .iter()
                .map(|record| shown_on(record))
                .find(|shown| &shown.event_id == alert)
                .unwrap_or_else(|| panic!("{from}: no turn records checking {alert}"));
            assert!(
                Path::new(&shown.path).is_absolute(),
                "{from}: {}",
                shown.path
            );
            let fetched = std::fs::read(&shown.path)
                .unwrap_or_else(|error| panic!("{from}: {} is unreadable: {error}", shown.path));
            assert_eq!(
                &fetched,
                image_of(alert),
                "{from}: the image recorded for {alert} is not the one its turn was handed"
            );
        }
    }

    // Read after the second turn ran, the first turn's image is not the latest.
    let latest = shown_on(watched.last().expect("a latest assessment"));
    assert_eq!(latest.event_id, second);
    let first_shown = watched
        .iter()
        .map(shown_on)
        .find(|shown| shown.event_id == first)
        .expect("the first turn is watched");
    assert_ne!(first_shown.path, latest.path);
    assert_ne!(
        std::fs::read(&first_shown.path).expect("readable"),
        std::fs::read(&latest.path).expect("readable"),
        "the first turn's image, fetched after the second ran, is the latest image"
    );

    // A client presenting no credential is answered no path.
    let anonymous = Client::new(world.proxy.url(), Actor::Operator);
    assert!(
        anonymous.history(&print_id, Some(10)).is_err(),
        "a history read with no credential was answered"
    );
}

/// Sign the stand-in in where the server keeps the configured harness's
/// sign-in, and answer that directory, where each turn records its input.
fn signed_in(world: &World) -> PathBuf {
    let entry = printobserver_server::SIGN_INS
        .iter()
        .find(|entry| entry.identity() == "claude-code")
        .expect("the configured harness is in the adapter's table");
    let directory = entry.directory(&world.root.path().join("state"));
    std::fs::create_dir_all(&directory).expect("the sign-in directory");
    std::fs::write(directory.join(SIGNED_IN), format!("{SIGN_IN_STATE}\n"))
        .expect("the stand-in's sign-in is writable");
    directory
}
