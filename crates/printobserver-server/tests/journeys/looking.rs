//! A fresh look at a print, through the real route.
//!
//! What the command-line tier proves of a look end to end — a frame, no camera,
//! a refused wait, an early return — this tier proves at the route beside the
//! two things only the server can show: a camera that fails is recorded
//! against the look that asked it, and a look that is waiting holds none of the
//! workers the rest of the API answers on.

use core::time::Duration;
use std::time::Instant;

use printobserver_core::store::HistoryQuery;
use printobserver_core::{CameraLookPayload, PortFailurePayload, PortFailureSite};
use printobserver_types::serde_json::Value;

use crate::agent::StandInAgent;
use crate::http_host::{Host, image_host};
use crate::ingress::{post, snapshot_bytes, snapshot_png};
use crate::printer::RecordingPrinter;
use crate::world::{SECRET, World, failure_alert, set};

/// A world whose camera answers at `url`.
async fn with_camera(agent: std::sync::Arc<StandInAgent>, url: String) -> World {
    World::configured(RecordingPrinter::printing(), agent, |document| {
        let mut camera = toml::Table::new();
        camera.insert("snapshot_url".to_owned(), toml::Value::String(url));
        set(document, "camera", toml::Value::Table(camera));
    })
    .await
}

/// The look route for one print, waiting this long.
fn look_url(world: &World, print_id: printobserver_types::PrintId, wait_s: u32) -> String {
    format!(
        "{}?wait_s={wait_s}",
        world.operation_url("/v1/prints/{print_id}/look", print_id)
    )
}

/// A camera that will not give a frame is recorded as a port failure at the
/// camera against the look, which is already in the history; the look answers
/// with no frame rather than failing.
#[tokio::test(flavor = "multi_thread")]
async fn a_camera_that_gives_no_frame_is_recorded_against_the_look() {
    for camera in [
        Host::answering("500 Internal Server Error", "text/plain", b"no".to_vec()).await,
        Host::serving("text/html", b"<html>a login page</html>".to_vec()).await,
    ] {
        let world = with_camera(StandInAgent::new(), camera.url()).await;
        let print_id = world.open_print().await;

        let (status, look) = world.get(&look_url(&world, print_id, 0)).await;
        assert_eq!(status, reqwest::StatusCode::OK, "{look}");
        assert!(look.get("frame").is_none(), "{look}");
        assert!(look.get("image_path").is_none(), "{look}");
        let look_id = look["event"]["id"]
            .as_str()
            .expect("the look is an event")
            .to_owned();

        let history = world
            .stores
            .events
            .history(HistoryQuery {
                print_id,
                kinds: Vec::new(),
                since: None,
                until: None,
                limit: Some(10),
            })
            .await
            .expect("the history reads");
        let failure = history
            .iter()
            .find_map(printobserver_types::EventRecord::payload_as::<PortFailurePayload>)
            .expect("the camera's failure is recorded")
            .expect("of its own type");
        assert_eq!(failure.site, PortFailureSite::CameraLook);
        assert_eq!(failure.event_id.to_string(), look_id);
        assert!(
            history.iter().any(|event| event.id.to_string() == look_id
                && event.payload_as::<CameraLookPayload>().is_some()),
            "the look is not in the history it was recorded against"
        );
        world.server.stop().await;
    }
}

/// A look that is waiting holds no worker the API answers on: while several
/// wait at once, a read is answered at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_look_holds_no_worker_the_api_answers_on() {
    let world = World::open().await;
    let print_id = world.open_print().await;
    let url = look_url(&world, print_id, 3);
    let looks: Vec<_> = (0..6)
        .map(|_| {
            let client = world.client.clone();
            let url = url.clone();
            tokio::spawn(async move { client.get(url).send().await.map(|answer| answer.status()) })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(300)).await;

    let started = Instant::now();
    let (status, _) = world
        .get(&world.operation_url("/v1/prints/{print_id}/status", print_id))
        .await;
    let answered = started.elapsed();
    assert_eq!(status, reqwest::StatusCode::OK);
    assert!(
        answered < Duration::from_secs(2),
        "a status read waited {answered:?} behind looks that were waiting"
    );
    for look in looks {
        let status = look
            .await
            .expect("the look ends")
            .expect("the look answers");
        assert_eq!(status, reqwest::StatusCode::OK);
    }
    world.server.stop().await;
}

/// A look inside a running turn returns the moment an event for its print
/// arrives, carrying it, and the look's own record names what it delivered.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_returns_early_with_what_arrived() {
    let host = image_host(snapshot_bytes()).await;
    let agent = StandInAgent::new();
    agent.taking(Duration::from_secs(20));
    let world = with_camera(agent, host.url()).await;
    let alert = failure_alert(4211, &host.url()).to_string();

    assert_eq!(
        post(&world, &alert, Some(SECRET)).await,
        reqwest::StatusCode::ACCEPTED
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while world.agent.turns().is_empty() {
        assert!(Instant::now() < deadline, "no turn started");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let print_id = world.agent.turns()[0].print_id;

    let started = Instant::now();
    let looking = {
        let client = world.client.clone();
        let url = look_url(&world, print_id, 60);
        tokio::spawn(async move {
            client
                .get(url)
                .send()
                .await
                .expect("the look answers")
                .json::<Value>()
                .await
                .expect("the look is JSON")
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        post(&world, &alert, Some(SECRET)).await,
        reqwest::StatusCode::ACCEPTED
    );
    let look = looking.await.expect("the look ends");
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "the look waited out its whole wait: {:?}",
        started.elapsed()
    );
    let arrived = look["arrived"]
        .as_array()
        .expect("the look carries what arrived");
    assert_eq!(arrived.len(), 1, "{look}");
    assert_eq!(arrived[0]["kind"], "obico_failure_alert");
    assert_eq!(
        look["event"]["payload"]["delivered"][0], arrived[0]["id"],
        "the look's record does not name what it delivered: {look}"
    );
    assert!(look["frame"].is_object(), "{look}");
    assert_eq!(
        world.agent.turns().len(),
        1,
        "the arrival started a second turn"
    );
    world.server.stop().await;
}

/// A wait longer than the supervisor allows is refused rather than shortened,
/// and a print nothing is held under is refused before any wait.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_too_long_or_a_print_unknown_is_refused_at_once() {
    let world = World::open().await;
    let print_id = world.open_print().await;
    let started = Instant::now();
    let (status, refused) = world.get(&look_url(&world, print_id, 91)).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused.to_string().contains("90"), "{refused}");
    let (status, _) = world
        .get(&look_url(&world, printobserver_types::PrintId::new(), 60))
        .await;
    assert_eq!(status, reqwest::StatusCode::NOT_FOUND);
    assert!(started.elapsed() < Duration::from_secs(5));
    world.server.stop().await;
}

/// A printer that cannot be read leaves the look's printer and job absent, and
/// the look is still taken, framed and written down.
#[tokio::test(flavor = "multi_thread")]
async fn a_printer_that_cannot_be_read_leaves_the_looks_reads_absent() {
    let host = image_host(snapshot_bytes()).await;
    let world = with_camera(StandInAgent::new(), host.url()).await;
    let print_id = world.open_print().await;
    world.printer.unreadable(true);

    let (status, look) = world.get(&look_url(&world, print_id, 0)).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{look}");
    assert!(look.get("printer").is_none(), "{look}");
    assert!(look.get("job").is_none(), "{look}");
    assert_eq!(look["detector_paused"], false);
    assert!(look["frame"].is_object(), "{look}");
    assert_eq!(look["event"]["kind"], "camera_look");
    world.server.stop().await;
}

/// A frame the store will not keep is recorded as a port failure at the camera
/// against the look, and the look answers with no frame.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_frame_the_store_will_not_keep_is_recorded_against_the_look() {
    use std::os::unix::fs::PermissionsExt as _;

    let host = image_host(snapshot_bytes()).await;
    let world = with_camera(StandInAgent::new(), host.url()).await;
    let print_id = world.open_print().await;
    let images = world.state_dir().join("images");
    std::fs::create_dir_all(&images).expect("the images directory");
    std::fs::set_permissions(&images, std::fs::Permissions::from_mode(0o500))
        .expect("the images directory can be made read-only");

    let (status, look) = world.get(&look_url(&world, print_id, 0)).await;
    std::fs::set_permissions(&images, std::fs::Permissions::from_mode(0o700))
        .expect("the images directory can be made writable again");
    assert_eq!(status, reqwest::StatusCode::OK, "{look}");
    assert!(look.get("frame").is_none(), "{look}");
    assert!(look.get("image_path").is_none(), "{look}");
    let history = world
        .stores
        .events
        .history(HistoryQuery {
            print_id,
            kinds: Vec::new(),
            since: None,
            until: None,
            limit: Some(10),
        })
        .await
        .expect("the history reads");
    let failure = history
        .iter()
        .find_map(printobserver_types::EventRecord::payload_as::<PortFailurePayload>)
        .expect("the store's refusal is recorded")
        .expect("of its own type");
    assert_eq!(failure.site, PortFailureSite::CameraLook);
    assert_eq!(
        failure.event_id.to_string(),
        look["event"]["id"].as_str().expect("the look's own event")
    );
    world.server.stop().await;
}

/// A look at the printer, with no print named, takes a frame now and keeps it
/// with its look in the printer's own history rather than any print's: an
/// open print's history gains nothing, and the look waits the seconds it was
/// asked to on nothing that arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_at_the_printer_is_kept_as_the_printers_own() {
    let host = image_host(snapshot_bytes()).await;
    let world = with_camera(StandInAgent::new(), host.url()).await;
    let print_id = world.open_print().await;

    let started = Instant::now();
    let (status, look) = world.get(&world.url("/look?wait_s=1")).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{look}");
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "the look did not wait the second it was asked to"
    );
    assert_eq!(look["event"]["kind"], "camera_look", "{look}");
    assert!(look["event"].get("print_id").is_none(), "{look}");
    assert_eq!(look["event"]["payload"]["waited_s"], 1, "{look}");
    assert_eq!(look["detector_paused"], false, "{look}");
    let path = look["image_path"].as_str().expect("the frame's path");
    is_the_frame_over_its_sheets_edges(
        &std::fs::read(path).expect("the image is on disk"),
        &snapshot_bytes(),
    );
    assert_eq!(look["image_kind"], "whole_frame", "{look}");
    assert_eq!(look["image_fallback"]["code"], "no_print", "{look}");
    let history = world
        .stores
        .events
        .history(HistoryQuery {
            print_id,
            kinds: Vec::new(),
            since: None,
            until: None,
            limit: Some(10),
        })
        .await
        .expect("the history reads");
    assert!(
        history
            .iter()
            .all(|event| event.payload_as::<CameraLookPayload>().is_none()),
        "the printer's look was written into an open print's history: {history:?}"
    );

    let (status, refused) = world.get(&world.url("/look?wait_s=91")).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{refused}");
    world.server.stop().await;
}

/// A camera frame kept losslessly, as a PNG, is a picture as a JPEG one is:
/// judged whole, kept as the bytes the camera served, and drawn on — the
/// printer's image of it is the frame over its sheet's edges, as for the JPEG
/// it was decoded from.
#[tokio::test(flavor = "multi_thread")]
async fn a_lossless_png_frame_is_kept_and_drawn_on_as_a_jpeg_one_is() {
    use sha2::Digest as _;
    let png = snapshot_png();
    let host = Host::serving("image/png", png.clone()).await;
    let world = with_camera(StandInAgent::new(), host.url()).await;

    let (status, look) = world.get(&world.url("/look?wait_s=0")).await;

    assert_eq!(status, reqwest::StatusCode::OK, "{look}");
    assert_eq!(look["event"]["kind"], "camera_look", "{look}");
    assert_eq!(
        look["frame"]["sha256"].as_str(),
        Some(format!("{:x}", sha2::Sha256::digest(&png)).as_str()),
        "the frame kept is not the PNG the camera served: {look}"
    );
    assert_eq!(look["image_kind"], "whole_frame", "{look}");
    let path = look["image_path"].as_str().expect("the image's path");
    is_the_frame_over_its_sheets_edges(&std::fs::read(path).expect("the image is on disk"), &png);
    world.server.stop().await;
}

/// A look at the printer's image of a recorded frame: the frame itself, scaled
/// to 1280 wide under a band naming it — as it is on the sheet and its clips,
/// and dimmed beyond them — over a close-up of its sheet's edges.
fn is_the_frame_over_its_sheets_edges(shown: &[u8], frame: &[u8]) {
    let located = printobserver_panels::sheet_edges(&printobserver_panels::SheetEdgesInputs {
        frame_jpeg: frame,
        calibration: None,
    })
    .expect("the recorded frame decodes")
    .expect("the sheet is located in the recorded frame");
    let shown = image::load_from_memory(shown)
        .expect("the look's image decodes")
        .to_luma8();
    let frame = image::load_from_memory(frame)
        .expect("the recorded frame decodes")
        .to_luma8();
    let height = frame.height() * 1280 / frame.width();
    let frame =
        image::imageops::resize(&frame, 1280, height, image::imageops::FilterType::Triangle);
    assert_eq!(shown.width(), 1280, "panel 1 is the whole frame's width");
    assert!(
        shown.height() > 32 + height + 32,
        "no close-up under the whole frame: {}x{}",
        shown.width(),
        shown.height()
    );
    let (mut off, mut samples) = (0.0, 0.0);
    for y in (0..height).step_by(9) {
        for x in (0..1280).step_by(9) {
            let point = [
                (f64::from(x) + 0.5) / located.whole_scale,
                (f64::from(y) + 0.5) / located.whole_scale,
            ];
            let share = if located.outline_whole && located.outside_the_clips(point) {
                printobserver_panels::sheet_edges::DIMMED
            } else {
                1.0
            };
            off += (f64::from(shown.get_pixel(x, y + 32).0[0])
                - f64::from(frame.get_pixel(x, y).0[0]) * share)
                .abs();
            samples += 1.0;
        }
    }
    assert!(
        off / samples < 4.0,
        "panel 1 is {} grey levels off the frame, dimmed beyond its sheet and clips",
        off / samples
    );
}
