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
//! ([`parked_at`]). Each check is held open while the
//! journey moves the printer on, so every check reads exactly the bed and the
//! frame the journey means.
//!
//! The recorded PETG funnel print's frame of the head parked at layer 172 is
//! the one this repository knocks out of place for its real-print case
//! ([`knocked_out_of_place`]): a journey shows it to a check through the real
//! server, and holds the case's committed copy to being exactly that frame.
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
    Camera, FIRST_LAYER, FRAMES, Journey, PETG, adopted, alert, aligned, block_under,
    calibration_at, committed, expected_check, frame, index_of, position_at, position_laying,
    sha256, shifted, slice,
};
use crate::installed_detector::INSTALLERS;
use crate::lean_checks::handed;
use crate::recorded_prints::{
    CASE, SLICE, calibration, job_at, kept, write_the_recorded_alignment,
};
use crate::world::{OPERATOR, presenting};

/// How far a parked CORE One lowers its bed, in millimetres.
const PARKED_DROP_MM: f64 = 50.0;

/// How far a frame is shifted to show the camera knocked out of place: past
/// the calibration's drift tolerance of 6 px, inside its landmarks' search.
const KNOCKED_PX: u32 = 20;

/// The recorded frame of the head parked at layer 172, its bed lowered.
const PARKED_AT_172: &str = "05-hairs-head-parked.jpg";

/// The real-print case's copy of that frame with the camera knocked out of
/// place, made by [`knocked_out_of_place`].
const KNOCKED_AT_172: &str = "05-hairs-head-parked-camera-knocked.jpg";

/// How far [`knocked_out_of_place`] scales a frame about its centre, in
/// hundredths.
const KNOCKED_SCALE_PERCENT: u32 = 103;

/// How far [`knocked_out_of_place`] then moves it, right and down, in pixels.
const KNOCKED_SHIFT_PX: (i64, i64) = (32, 20);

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

/// Synthetic: a position report for the head parked at the front with the bed
/// at `z_mm`, in the format of the recorded stall's parked lines
/// (`support/printer_stop_fixture.rs`), for a plan whose layer height is not the
/// recorded print's.
pub(crate) fn parked_at(z_mm: f64) -> String {
    format!("Recv: X:202.00 Y:-13.00 Z:{z_mm:.2} E:91.75 Count A:19200 B:21841 Z:27636")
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

/// Hold a check to the frame as the camera took it, scaled whole with nothing
/// drawn on it.
fn the_whole_frame(handed: &Handed, frame: &[u8]) {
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
}

/// Hold a check to the whole frame given for the bed lowered `lowered_mm`:
/// the frame as the camera took it, scaled whole with nothing drawn, its code
/// `bed_lowered`, and its message saying how far the bed is down, that it is
/// expected while the printer waits, that the frame is compared with none
/// taken at the plan's height, that only `camera_view` says the camera
/// moved, and that no pause is asked while it waits, which would stop the
/// print again once a person continues it.
fn the_whole_frame_for_a_lowered_bed(handed: &Handed, frame: &[u8], lowered_mm: f64) {
    the_whole_frame(handed, frame);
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
            && message.contains("compare nothing in it with a frame taken at the plan's height")
            && message.contains("only `camera_view` says whether the camera moved")
            && message.contains(
                "while it waits, ask no pause: one asked now stops the print again once a person continues it"
            ),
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
/// at the plan's height or lowered. A look while the bed is lowered is shown
/// the whole frame for it too, and once the job has moved on past where the
/// bed was last reported, with no report since, a check is told no bed at
/// all. Nothing asks the printer for its position while the job prints.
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
            Scripted::frame(frames[1].clone()),
            Scripted::frame(frames[2].clone()),
            Scripted::frame(knocked.clone()),
            Scripted::frame(knocked_lowered.clone()),
            Scripted::frame(knocked.clone()),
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
    the_bed_is(&parked, parked_mm, plan_z_mm, Some(PARKED_DROP_MM));
    assert_eq!(parked.facts["camera_view"], "in_place", "{}", parked.facts);
    the_whole_frame_for_a_lowered_bed(&parked, &frames[1], PARKED_DROP_MM);
    a_look_is_shown_the_whole_frame_for_the_lowered_bed(&started.server, print_id).await;

    // The bed back at the plan's height, a lift short of 5 mm above it:
    // the three-panel image as today, the parked frame no panel 3 of it.
    let lifted_mm = ((plan_z_mm + 0.4) * 100.0).round() / 100.0;
    reports_the_bed_at(&journey, &started.server, print_id, lifted_mm).await;
    let lifted = read(&checks.next().await);
    the_bed_is(&lifted, lifted_mm, plan_z_mm, None);
    assert_eq!(lifted.facts["camera_view"], "in_place", "{}", lifted.facts);
    assert_eq!(lifted.situation.get("image_fallback"), None);
    the_three_panel_image_as_today(
        &lifted,
        &expected_check(
            &index,
            walls,
            &frames[2],
            Some((&frames[0], first_at)),
            &url,
            &calibration_at(&calibration, &url),
            Some(correction_px),
        )
        .jpeg,
    );

    // The camera knocked out of place, the bed at the plan's height.
    let moved = read(&checks.next().await);
    assert_eq!(moved.facts["camera_view"], "moved", "{}", moved.facts);
    assert_eq!(
        moved.situation["image_fallback"]["code"], "view_refit_rejected",
        "{}",
        moved.situation
    );

    // The bed parks again with the camera still out of place: moved still,
    // and the lowered bed told again in full, as at the first stop, rather
    // than as a reason an earlier check already told.
    reports_the_bed_at(&journey, &started.server, print_id, parked_mm).await;
    let moved_lowered = read(&checks.next().await);
    assert_eq!(moved_lowered.facts["camera_view"], "moved");
    the_bed_is(&moved_lowered, parked_mm, plan_z_mm, Some(PARKED_DROP_MM));
    the_whole_frame_for_a_lowered_bed(&moved_lowered, &knocked_lowered, PARKED_DROP_MM);
    told_no_bed_once_the_job_moves_on(&journey, &mut checks, walls).await;
    checks.release();
    asked_no_position_while_printing(&journey);
    started.server.stop().await;
}

/// The operator's look while the bed is lowered: the whole frame, its reason
/// the lowered bed.
async fn a_look_is_shown_the_whole_frame_for_the_lowered_bed(server: &Running, print_id: PrintId) {
    let look: Value = presenting(OPERATOR)
        .get(format!("{}/prints/{print_id}/look", server.base_url()))
        .send()
        .await
        .expect("the server answers")
        .json()
        .await
        .expect("JSON");
    assert_eq!(look["image_kind"], "whole_frame", "{look}");
    assert_eq!(look["image_fallback"]["code"], "bed_lowered", "{look}");
}

/// The job moves on past where the bed was last reported by more than a
/// host's sent lines, and no report comes: the printer is laying the plan
/// again, so the next check is told no bed, and no lowered one.
async fn told_no_bed_once_the_job_moves_on(journey: &Journey, checks: &mut Checks<'_>, from: u64) {
    journey.at(from + 3 * printobserver_core::PLANNED_CHANGE_REACH_BYTES);
    let moved_on = read(&checks.next().await);
    assert_eq!(moved_on.facts.get("bed"), None, "{}", moved_on.facts);
    assert_ne!(
        moved_on.situation["image_fallback"]["code"], "bed_lowered",
        "{}",
        moved_on.situation
    );
}

/// Hold a check's facts to the bed at `z_mm` against the plan's height there,
/// and how far below it the bed stands when it is lowered.
fn the_bed_is(handed: &Handed, z_mm: f64, expected_z_mm: f64, lowered_mm: Option<f64>) {
    // The plan's height there is the layer's own, stated once.
    assert_eq!(
        handed.facts["slicer"]["z_mm"],
        json!(expected_z_mm),
        "{}",
        handed.facts
    );
    let mut bed = json!({ "z_mm": z_mm });
    if let Some(lowered_mm) = lowered_mm {
        bed["lowered_mm"] = json!(lowered_mm);
    }
    assert_eq!(handed.facts["bed"], bed, "{}", handed.facts);
}

/// Hold a check to the three-panel image it is shown today, byte for byte.
fn the_three_panel_image_as_today(handed: &Handed, expected: &[u8]) {
    assert_eq!(
        handed.situation["image_kind"], "three_panel",
        "{}",
        handed.situation
    );
    assert_eq!(
        handed.image, expected,
        "the check within 5 mm is the three-panel image it is today"
    );
    let decoded = image::load_from_memory(&handed.image)
        .expect("an image")
        .to_rgb8();
    assert_eq!(decoded.dimensions(), (1024, IMAGE_HEIGHT));
}

/// Hold the scripted printer to having been sent no position query while its
/// job printed.
fn asked_no_position_while_printing(journey: &Journey) {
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
}

/// A frame as a camera knocked out of place takes it: scaled up by
/// [`KNOCKED_SCALE_PERCENT`] about its centre and moved [`KNOCKED_SHIFT_PX`],
/// the edge it uncovers mid grey, encoded as a JPEG of quality 70, as small as the recorded frames. Every
/// landmark lands past the calibration's 6 px tolerance and inside its 96 px
/// search, so the camera is found, and found moved.
pub(crate) fn knocked_out_of_place(bytes: &[u8]) -> Vec<u8> {
    let source = image::load_from_memory(bytes).expect("a frame").to_rgb8();
    let (width, height) = source.dimensions();
    let scaled = image::imageops::resize(
        &source,
        width * KNOCKED_SCALE_PERCENT / 100,
        height * KNOCKED_SCALE_PERCENT / 100,
        image::imageops::FilterType::Triangle,
    );
    let mut knocked = image::RgbImage::from_pixel(width, height, image::Rgb([128, 128, 128]));
    let centred = |frame: u32, grown: u32| (i64::from(frame) - i64::from(grown)) / 2;
    image::imageops::replace(
        &mut knocked,
        &scaled,
        centred(width, scaled.width()) + KNOCKED_SHIFT_PX.0,
        centred(height, scaled.height()) + KNOCKED_SHIFT_PX.1,
    );
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 70)
        .encode_image(&knocked)
        .expect("the frame encodes");
    jpeg
}

/// The SHA-256 of a committed real-print file: the object its Git LFS pointer
/// names, which a checkout that has not fetched it holds, or its own bytes'.
fn committed_sha256(relative: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{relative}: {error}"));
    std::str::from_utf8(&bytes)
        .ok()
        .filter(|text| text.starts_with("version https://git-lfs.github.com/spec/"))
        .and_then(|pointer| {
            pointer
                .lines()
                .find_map(|line| line.strip_prefix("oid sha256:"))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| sha256(&bytes))
}

/// The real-print case's knocked frame is the recorded parked frame knocked
/// out of place, byte for byte, so what the replay shows the agent is what
/// the journey below shows the server.
#[test]
fn the_cases_knocked_frame_is_the_recorded_one_knocked_out_of_place() {
    assert_eq!(
        committed_sha256(&format!("tests/real-prints/{CASE}/{KNOCKED_AT_172}")),
        sha256(&knocked_out_of_place(&frame(CASE, PARKED_AT_172))),
    );
}

/// The recorded frame of the head parked at layer 172, its camera knocked out
/// of place, is told the camera moved with the bed lowered 50 mm, and is
/// shown the whole frame for the lowered bed.
#[tokio::test(flavor = "multi_thread")]
async fn a_knocked_camera_over_a_lowered_bed_of_the_recorded_print_is_told_moved() {
    let bytes = slice(SLICE);
    let kept = kept(bytes.len());
    let first = &kept[0];
    let parked = kept
        .iter()
        .find(|one| one.file == PARKED_AT_172)
        .expect("the case keeps the frame");
    assert!(parked.parked, "{} is of the head parked", parked.file);
    let journey = Journey::new(INSTALLERS[0], &bytes, first.position);
    let (print_id, _) = aligned(
        &journey,
        &calibration(),
        frame(CASE, &first.file),
        first.position,
    )
    .await;
    write_the_recorded_alignment(&journey, print_id);
    job_at(&journey, bytes.len(), parked.position, false);
    let knocked = knocked_out_of_place(&frame(CASE, PARKED_AT_172));
    let camera = Camera {
        host: ScriptedHost::answering(vec![Scripted::frame(knocked.clone())]).await,
        calibration: Some(calibration()),
        snapshot: true,
    };
    let detector = ScriptedHost::answering(vec![Scripted::frame(knocked.clone())]).await;
    let started = journey.start(&camera, 3600, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id);
    let parked_mm = ((parked.z_mm + PARKED_DROP_MM) * 100.0).round() / 100.0;
    reports_the_bed_at(&journey, &started.server, print_id, parked_mm).await;

    alert(&started.server, &detector.url()).await;
    let shown = read(&journey.runs(1).await[0]);
    assert_eq!(shown.facts["camera_view"], "moved", "{}", shown.facts);
    the_bed_is(&shown, parked_mm, parked.z_mm, Some(PARKED_DROP_MM));
    the_whole_frame_for_a_lowered_bed(&shown, &knocked, PARKED_DROP_MM);
    asked_no_position_while_printing(&journey);
    started.server.stop().await;
}
