//! A lowered bed told as one, and a moved camera told whatever the bed does.
//!
//! When a printer parks, its bed drops — 50 mm on a Prusa CORE One — so the
//! part looks lower and smaller in the camera's frame while the camera has not
//! moved. The bed's height comes from the position reports already arriving on
//! the printer's terminal, and the camera's verdict from the landmark
//! judgement the server makes of each check's frame.
//!
//! The server is the real composition the composite-check journeys run: the
//! `OctoPrint` adapter against the scripted `OctoPrint` printing the jar top's
//! own slice, a scripted camera answering that print's recorded frames (plain
//! copies in `printobserver-panels`' fixtures) in turn, the committed
//! calibration, and the real supervisor port with only the paid provider
//! replaced by this crate's responder. The position reports are pushed on the
//! scripted instance's push socket, in the firmware's own format
//! (`support/printer_stop_fixture.rs`). Each check is held open while the
//! journey moves the printer on, so every check reads exactly the bed and the
//! frame the journey means.
//!
//! What is asserted is what the turn was handed — the facts and the situation
//! in its prompt, and the image attached to it — and what the scripted
//! printer received.

use core::time::Duration;
use std::path::PathBuf;

use printobserver_panels::compose::IMAGE_HEIGHT;
use printobserver_server::{PrintAlignment, Running};
use printobserver_types::serde_json::{Value, json};
use printobserver_types::{PrintId, Timestamp};
use tempfile::TempDir;

use crate::camera_host::{Scripted, ScriptedHost};
use crate::composite_checks::{
    Camera, FIRST_LAYER, FRAMES, Journey, PETG, adopted, aligned, block_under, calibration_at,
    committed, expected_check, frame, index_of, position_at, position_laying, shifted, slice,
};
use crate::installed_detector::INSTALLERS;
use crate::lean_checks::handed;
use crate::printer_stop_fixture::parked_at;
use crate::world::{OPERATOR, presenting};

/// How far a parked CORE One lowers its bed, in millimetres.
const PARKED_DROP_MM: f64 = 50.0;

/// How far a frame is shifted to show the camera knocked out of place: past
/// the calibration's drift tolerance of 6 px, inside its landmarks' search.
const KNOCKED_PX: u32 = 20;

/// The seconds between two checks: long enough that a check released is held
/// again before the next one starts.
const INTERVAL_S: i64 = 2;

/// How long a journey waits for what the server should take in.
const PATIENCE: Duration = Duration::from_secs(30);

/// A journey's checks, each held open until the journey lets it go.
struct Checks<'a> {
    journey: &'a Journey,
    hold: PathBuf,
    count: usize,
}

impl<'a> Checks<'a> {
    /// Hold the first check when it comes.
    fn holding(journey: &'a Journey) -> Self {
        let hold = journey.root.path().join("hold");
        std::fs::write(&hold, b"").expect("the hold is writable");
        Self {
            journey,
            hold,
            count: 0,
        }
    }

    /// The next check: the one before it let go, and this one held as it
    /// comes.
    async fn next(&mut self) -> Value {
        if self.count > 0 {
            std::fs::remove_file(&self.hold).expect("the hold is removable");
            tokio::time::sleep(Duration::from_millis(400)).await;
            std::fs::write(&self.hold, b"").expect("the hold is writable");
        }
        self.count += 1;
        let seen = self.journey.runs(self.count).await;
        seen[self.count - 1].clone()
    }

    /// Let the last check go.
    fn release(self) {
        let _ = std::fs::remove_file(&self.hold);
    }
}

/// What one check was handed: its event, its facts, its situation and its
/// image.
struct Handed {
    event: Value,
    facts: Value,
    situation: Value,
    image: Vec<u8>,
}

/// Read what one check's harness process was handed.
fn read(seen: &Value) -> Handed {
    let (prompt, image) = handed(seen);
    Handed {
        event: block_under(&prompt, "## The event"),
        facts: block_under(&prompt, "## The print's facts"),
        situation: block_under(&prompt, "## The situation when this turn began"),
        image,
    }
}

/// The print's context, as a client reads it.
async fn context(server: &Running, print_id: PrintId) -> Value {
    let body: Value = presenting(OPERATOR)
        .get(format!("{}/prints/{print_id}/context", server.base_url()))
        .send()
        .await
        .expect("the server answers")
        .json()
        .await
        .expect("JSON");
    body["context"].clone()
}

/// Push one position report on the printer's terminal, and wait until a
/// client's context read says the server took it: the bed at `z_mm`.
async fn reports_the_bed_at(journey: &Journey, server: &Running, print_id: PrintId, z_mm: f64) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while journey.octoprint.open_sockets() == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the push socket opens"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    journey.octoprint.pushes_logs(&[&parked_at(z_mm)]);
    loop {
        if context(server, print_id).await["bed"]["z_mm"] == json!(z_mm) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the server took the bed at Z {z_mm}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// When a check's frame was captured, as its event says.
fn captured(handed: &Handed) -> Timestamp {
    printobserver_types::serde_json::from_value(
        handed.event["payload"]["frame_captured_at"].clone(),
    )
    .expect("the event says when its frame was captured")
}

/// Hold a check to the whole frame given for the bed lowered `lowered_mm`:
/// the frame as the camera took it, scaled whole with nothing drawn, its code
/// `bed_lowered`, and its message saying how far the bed is down and that it
/// is expected while the printer waits.
fn the_whole_frame_for_a_lowered_bed(handed: &Handed, frame: &[u8], lowered_mm: f64) {
    assert_eq!(
        handed.situation["image_kind"], "whole_frame",
        "{}",
        handed.situation
    );
    assert_eq!(
        handed.image,
        printobserver_panels::whole_frame(frame)
            .expect("the frame scales")
            .jpeg,
        "the check is shown the whole frame, nothing drawn on it"
    );
    assert_eq!(
        handed.situation["image_fallback"]["code"], "bed_lowered",
        "{}",
        handed.situation
    );
    let message = handed.situation["image_fallback"]["message"]
        .as_str()
        .expect("a message");
    assert!(
        message.contains(&format!("{lowered_mm:.0} mm below the plan's height"))
            && message.contains("expected while it waits")
            && message.contains("not because the camera moved"),
        "{message}"
    );
}

/// A printer that parks 50 mm below the plan's height with its camera in
/// place is told so: the turn's facts give the bed's reported height, the
/// plan's and the difference, and the camera in place; its image is the whole
/// frame with the code `bed_lowered`, no plan drawn at a height the bed is not
/// at. A bed within 5 mm of the plan changes nothing about the three-panel
/// image the check is shown today, and its facts carry no difference. A frame
/// whose landmarks stand past the tolerance is told the camera moved, the bed
/// at the plan's height or lowered. Nothing asks the printer for its position
/// while the job prints.
#[tokio::test(flavor = "multi_thread")]
async fn a_lowered_bed_is_told_as_one_and_a_moved_camera_as_moved() {
    let bytes = slice("jar-top-petg.gcode");
    let calibration = committed();
    let spool = TempDir::new().expect("a spool directory");
    let index = index_of(&bytes, &spool.path().join("index.gcode"));
    let past_first = position_at(&index, bytes.len(), 0.6);
    let walls = position_laying(
        &index,
        bytes.len(),
        position_at(&index, bytes.len(), 5.0),
        true,
    );
    let plan_z_mm = index
        .layer_at(walls)
        .and_then(|layer| index.layer_z_mm(layer))
        .expect("the walls' layer has a height");
    let journey = Journey::new(INSTALLERS[0], &bytes, past_first);
    let (print_id, verdict) =
        aligned(&journey, &calibration, frame(PETG, FIRST_LAYER), past_first).await;
    let PrintAlignment::Passed { correction_px, .. } = verdict else {
        panic!("the healthy first layer passes: {verdict:?}");
    };
    journey.at(walls);
    let frames = FRAMES.map(|file| frame(PETG, file));
    let knocked = shifted(&frames[1], KNOCKED_PX);
    let knocked_lowered = shifted(&frames[2], KNOCKED_PX);
    let camera = Camera {
        host: ScriptedHost::answering(vec![
            Scripted::frame(frames[0].clone()),
            Scripted::frame(frames[1].clone()),
            Scripted::frame(frames[2].clone()),
            Scripted::frame(knocked.clone()),
            Scripted::frame(knocked_lowered.clone()),
        ])
        .await,
        calibration: Some(calibration.clone()),
        snapshot: true,
    };
    let url = camera.host.url();
    let mut checks = Checks::holding(&journey);
    let started = journey.start(&camera, INTERVAL_S, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id);

    // A first check, with no position reported: no bed in its facts.
    let first = read(&checks.next().await);
    assert_eq!(first.facts.get("bed"), None, "{}", first.facts);
    assert_eq!(first.facts["camera_view"], "in_place", "{}", first.facts);
    let first_at = captured(&first);

    // The printer parks 50 mm below the plan's height; the camera is in place.
    let parked_mm = ((plan_z_mm + PARKED_DROP_MM) * 100.0).round() / 100.0;
    reports_the_bed_at(&journey, &started.server, print_id, parked_mm).await;
    let parked = read(&checks.next().await);
    assert_eq!(
        parked.facts["bed"],
        json!({
            "z_mm": parked_mm,
            "expected_z_mm": plan_z_mm,
            "lowered_mm": PARKED_DROP_MM,
        }),
        "{}",
        parked.facts
    );
    assert_eq!(parked.facts["camera_view"], "in_place", "{}", parked.facts);
    the_whole_frame_for_a_lowered_bed(&parked, &frames[1], PARKED_DROP_MM);

    // The bed back at the plan's height, a lift short of 5 mm above it:
    // the three-panel image as today, the parked frame no panel 3 of it.
    let lifted_mm = ((plan_z_mm + 0.4) * 100.0).round() / 100.0;
    reports_the_bed_at(&journey, &started.server, print_id, lifted_mm).await;
    let lifted = read(&checks.next().await);
    assert_eq!(
        lifted.facts["bed"],
        json!({ "z_mm": lifted_mm, "expected_z_mm": plan_z_mm }),
        "{}",
        lifted.facts
    );
    assert_eq!(lifted.facts["camera_view"], "in_place", "{}", lifted.facts);
    assert_eq!(
        lifted.situation["image_kind"], "three_panel",
        "{}",
        lifted.situation
    );
    assert_eq!(lifted.situation.get("image_fallback"), None);
    assert_eq!(
        lifted.image,
        expected_check(
            &index,
            walls,
            &frames[2],
            Some((&frames[0], first_at)),
            &url,
            &calibration_at(&calibration, &url),
            Some(correction_px),
        )
        .jpeg,
        "the check within 5 mm is the three-panel image it is today"
    );
    let decoded = image::load_from_memory(&lifted.image)
        .expect("an image")
        .to_rgb8();
    assert_eq!(decoded.dimensions(), (1024, IMAGE_HEIGHT));

    // The camera knocked out of place, the bed at the plan's height.
    let moved = read(&checks.next().await);
    assert_eq!(moved.facts["camera_view"], "moved", "{}", moved.facts);
    assert_eq!(
        moved.situation["image_fallback"]["code"], "view_refit_rejected",
        "{}",
        moved.situation
    );

    // The bed parks again with the camera still out of place: moved still.
    reports_the_bed_at(&journey, &started.server, print_id, parked_mm).await;
    let moved_lowered = read(&checks.next().await);
    assert_eq!(
        moved_lowered.facts["camera_view"], "moved",
        "{}",
        moved_lowered.facts
    );
    assert_eq!(
        moved_lowered.facts["bed"]["lowered_mm"],
        json!(PARKED_DROP_MM),
        "{}",
        moved_lowered.facts
    );
    assert_eq!(
        moved_lowered.situation["image_kind"], "whole_frame",
        "{}",
        moved_lowered.situation
    );
    assert_eq!(
        moved_lowered.image,
        printobserver_panels::whole_frame(&knocked_lowered)
            .expect("the frame scales")
            .jpeg
    );
    checks.release();

    let queried: Vec<(String, bool)> = journey
        .octoprint
        .commands()
        .into_iter()
        .filter(|(line, printing)| *printing && line.trim().starts_with("M114"))
        .collect();
    assert_eq!(
        queried,
        Vec::<(String, bool)>::new(),
        "the printer was asked its position while it printed"
    );
    started.server.stop().await;
}
