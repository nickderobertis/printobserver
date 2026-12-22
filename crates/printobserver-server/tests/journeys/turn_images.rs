//! The operator opens the very image each supervision turn was handed, by turn
//! or by the event it checked, from the watch stream and from history.
//!
//! The server here is [`composite_checks`](crate::composite_checks)' real
//! composition over a committed install template, with no calibration, so each
//! check is shown its frame scaled whole: a scripted camera answers two
//! different frames, one per scheduled check, and the real supervisor port and
//! `OneHarness` engine run each turn with only the paid provider process
//! replaced. What a turn was handed is read where the harness process received
//! it; what the operator is answered is read through the read API with the
//! operator's own credential, and the bytes at the path it answers are read off
//! this host — the server's own — as the answer says they are.

use std::collections::BTreeMap;

use printobserver_types::serde_json::{Value, json};

use crate::camera_host::{Scripted, ScriptedHost};
use crate::composite_checks::{Camera, Journey, adopted, block_under, slice};
use crate::installed_detector::INSTALLERS;
use crate::lean_checks::{handed, marked_frame_of};
use crate::world::{OPERATOR, presenting};

/// The template every journey here is configured from: what is recorded about
/// a turn does not depend on which installer wrote the configuration.
const INSTALLER: &str = INSTALLERS[0];

/// The slice the scripted job runs.
const SLICE: &str = "jar-top-petg.gcode";

/// Every agent assessment of one print, oldest first, as the events read — the
/// watch stream — answers them, read with the operator's credential.
async fn watched_assessments(base: &str, print_id: &str) -> Vec<Value> {
    let body: Value = presenting(OPERATOR)
        .get(format!(
            "{base}/events?print_id={print_id}&kinds=agent_assessment&limit=500"
        ))
        .send()
        .await
        .expect("the server answers")
        .json()
        .await
        .expect("JSON");
    body["events"]
        .as_array()
        .unwrap_or_else(|| panic!("an events read answers its events: {body}"))
        .clone()
}

/// The print's whole history, newest first, read with the operator's
/// credential.
async fn history(base: &str, print_id: &str) -> Vec<Value> {
    let body: Value = presenting(OPERATOR)
        .get(format!("{base}/prints/{print_id}/history?limit=1000"))
        .send()
        .await
        .expect("the server answers")
        .json()
        .await
        .expect("JSON");
    body["events"]
        .as_array()
        .unwrap_or_else(|| panic!("a history answers its events: {body}"))
        .clone()
}

/// The bytes at the path one assessment records its turn was handed, keyed by
/// the event that turn checked.
fn recorded_images(assessments: &[Value], from: &str) -> BTreeMap<String, Vec<u8>> {
    assessments
        .iter()
        .filter(|event| event["kind"] == "agent_assessment")
        .map(|event| {
            let shown = &event["payload"]["check_image"];
            let path = shown["path"]
                .as_str()
                .unwrap_or_else(|| panic!("{from}: a turn's image is recorded by path: {event}"));
            assert!(
                std::path::Path::new(path).is_absolute(),
                "{from}: the path is not absolute: {path}"
            );
            let bytes = std::fs::read(path)
                .unwrap_or_else(|error| panic!("{from}: {path} is unreadable: {error}"));
            let checked = shown["event_id"]
                .as_str()
                .unwrap_or_else(|| panic!("{from}: the image names no event: {event}"))
                .to_owned();
            (checked, bytes)
        })
        .collect()
}

/// The identifier of the event one run's harness was handed as its turn's.
fn event_of(run: &Value) -> String {
    let event = block_under(&handed(run).0, "## The event");
    event["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the event shown names no identifier: {event}"))
        .to_owned()
}

/// Two scheduled checks shown two different frames each leave the image their
/// turn was handed on their own assessment: read back from history and from
/// the watch stream, by the turn and by the observation it checked, each path
/// holds exactly the bytes that turn's harness received — the first turn's
/// still its own after the second ran, not the latest image.
#[tokio::test(flavor = "multi_thread")]
async fn each_turns_own_image_is_fetched_from_the_watch_and_history() {
    let journey = Journey::new(INSTALLER, &slice(SLICE), 0);
    let camera = Camera {
        host: ScriptedHost::answering(vec![
            Scripted::frame(marked_frame_of((1920, 1080))),
            Scripted::frame(marked_frame_of((1600, 900))),
        ])
        .await,
        calibration: None,
        snapshot: true,
    };
    let started = journey.start(&camera, 1, &json!([])).await;
    let base = started.server.base_url();
    let print_id = adopted(&started.server).await.to_string();
    let seen = journey.runs(2).await;

    // What each of the first two turns' harness was handed, by the event it
    // was about.
    let mut handed_by_event = BTreeMap::new();
    for run in &seen[..2] {
        handed_by_event.insert(event_of(run), handed(run).1);
    }
    let handed_images: Vec<&Vec<u8>> = handed_by_event.values().collect();
    assert_eq!(handed_images.len(), 2, "two turns checked one event");
    assert_ne!(
        handed_images[0], handed_images[1],
        "the two turns were handed one image, which proves nothing"
    );

    // Each turn's answer is written down after its harness returns.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
    let (watched, recorded) = loop {
        let watched = watched_assessments(&base, &print_id).await;
        let recorded = history(&base, &print_id).await;
        let watched_images = recorded_images(&watched, "the watch stream");
        if handed_by_event
            .keys()
            .all(|event| watched_images.contains_key(event))
        {
            break (watched, recorded);
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the two turns' assessments were never written: {watched:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };

    for (from, assessments) in [("the watch stream", &watched), ("history", &recorded)] {
        let images = recorded_images(assessments, from);
        for (event, image) in &handed_by_event {
            let fetched = images
                .get(event)
                .unwrap_or_else(|| panic!("{from}: no turn records checking {event}"));
            assert_eq!(
                fetched, image,
                "{from}: the image recorded for {event} is not the one its turn was handed"
            );
            assert!(
                recorded.iter().any(|stored| stored["id"] == json!(event)
                    && stored["kind"] == "periodic_observation"),
                "{from}: the image names {event}, which is no observation of the print"
            );
        }
    }

    // The first turn's image, read after the second turn ran, is still the
    // first turn's own rather than whatever was shown last.
    let first = event_of(&seen[0]);
    let watched_images = recorded_images(&watched, "the watch stream");
    let latest = watched
        .iter()
        .filter_map(|event| event["payload"]["check_image"]["event_id"].as_str())
        .next_back()
        .expect("a latest assessment");
    assert_ne!(first, latest, "the first turn is the latest");
    assert_eq!(watched_images[&first], handed_by_event[&first]);
    assert_ne!(
        watched_images[&first], watched_images[latest],
        "the first turn's image, fetched after later turns ran, is the latest image"
    );

    // Each turn's record is the turn's own: what its harness was told about
    // the image is recorded with it.
    for (index, run) in seen[..2].iter().enumerate() {
        let told = block_under(&handed(run).0, "## The situation when this turn began");
        let event = event_of(run);
        let shown = watched
            .iter()
            .map(|assessment| &assessment["payload"]["check_image"])
            .find(|shown| shown["event_id"] == json!(event))
            .expect("the turn's assessment is watched");
        assert!(
            told["image"].is_string(),
            "the turn was told nothing: {told}"
        );
        assert_eq!(shown["note"], told["image"], "{shown}");
        assert_eq!(shown["kind"], "whole_frame", "{shown}");
        // The reason is handed once a print: the first turn is told it, and
        // the second only that an earlier check told it, as its record says.
        assert_eq!(shown["fallback"], told["image_fallback"], "{shown}");
        if index == 0 {
            assert_eq!(shown["fallback"]["code"], "no_calibration", "{shown}");
        } else {
            assert_eq!(shown["fallback"], Value::Null, "{shown}");
        }
    }
    started.server.stop().await;
}

/// The same read with no credential is refused, and answers no path.
#[tokio::test(flavor = "multi_thread")]
async fn a_turns_image_is_not_answered_without_the_operators_credential() {
    let journey = Journey::new(INSTALLER, &slice(SLICE), 0);
    let camera = Camera {
        host: ScriptedHost::answering(vec![Scripted::frame(marked_frame_of((1920, 1080)))]).await,
        calibration: None,
        snapshot: true,
    };
    let started = journey.start(&camera, 1, &json!([])).await;
    let base = started.server.base_url();
    let print_id = adopted(&started.server).await.to_string();
    journey.runs(1).await;
    for target in [
        format!("{base}/prints/{print_id}/history?limit=1000"),
        format!("{base}/events?print_id={print_id}&kinds=agent_assessment"),
    ] {
        let response = reqwest::Client::new()
            .get(&target)
            .send()
            .await
            .expect("the server answers");
        assert_eq!(
            response.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "{target}"
        );
        let body = response.text().await.unwrap_or_default();
        assert!(!body.contains("check_image"), "{target}: {body}");
    }
    started.server.stop().await;
}

/// A turn handed no image — the camera answered no frame — records none: its
/// assessment carries no image at all rather than a path naming nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_handed_no_image_records_none() {
    let journey = Journey::new(INSTALLER, &slice(SLICE), 0);
    let camera = Camera {
        host: ScriptedHost::answering(vec![Scripted::refusing("404 Not Found", "no such stream")])
            .await,
        calibration: None,
        snapshot: true,
    };
    let started = journey.start(&camera, 1, &json!([])).await;
    let base = started.server.base_url();
    let print_id = adopted(&started.server).await.to_string();
    journey.runs(1).await;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
    let watched = loop {
        let watched = watched_assessments(&base, &print_id).await;
        if !watched.is_empty() {
            break watched;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no turn's assessment was written"
        );
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    for event in watched.iter().chain(history(&base, &print_id).await.iter()) {
        if event["kind"] == "agent_assessment" {
            assert!(
                event["payload"].get("check_image").is_none(),
                "a turn handed no image records one: {event}"
            );
        }
    }
    started.server.stop().await;
}
