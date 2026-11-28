//! A print started under an aligned camera check, drawn through that check's
//! correction from its first check.
//!
//! The server is the real composition over the scripted `OctoPrint` and a
//! scripted camera, as the composite-check journeys run it, configured with
//! the `core-one-2026-11-27.json` calibration. The camera is first checked on
//! the empty sheet, as the operator checks it before a print, and the print is
//! then started naming that check. Its frames are the 2026-11-28 print's own,
//! taken while the toolhead stood over the box, whose first-layer judgements
//! found the toolhead 46.04 and 42.38 px from where the calibration draws the
//! box, and which v0.17.0 showed as the plain frame for it. The slice is that
//! print's, with its two `M600` lines made comments of the same length so no
//! planned change interposes a check of its own and every byte offset stays the
//! print's. Each check is held open while the journey moves the job on, so
//! every check reads exactly the frame and position the journey means.

use core::time::Duration;
use std::path::PathBuf;

use printobserver_octoprint::standin::JobScript;
use printobserver_server::Running;
use printobserver_types::serde_json::{Value, json};
use printobserver_types::{PrintId, Timestamp};

use crate::camera_host::{Scripted, ScriptedHost};
use crate::composite_checks::{
    Camera, FILE, Journey, block_under, calibration_at, expected_composite, frame, index_of,
    sha256, slice,
};
use crate::lean_checks::handed;
use crate::world::{OPERATOR, presenting};

/// The installer whose template the journeys run.
const INSTALLER: &str = "scripts/install.sh";

/// The print the frames are of.
const CASE: &str = "two-colour-box-2026-11-28";

/// The seconds between two checks.
const INTERVAL_S: i64 = 2;

/// The checks v0.17.0 showed as the plain frame, each with the file position
/// it was taken at: at 07:00 the first-layer search found the toolhead 46.04
/// px off, at 07:07 42.38 px off, and at 07:09 the box beside the head.
const JUDGED: [(&str, u64); 3] = [
    ("070026-94b6cef20a02.jpg", 24_174),
    ("070721-f07bf91246a3.jpg", 39_844),
    ("070922-de189020b6f6.jpg", 51_973),
];

/// A later position of the print, for a check whose camera has moved.
const LATER: u64 = 60_000;

/// The calibration the frames were taken under.
fn calibration() -> Value {
    printobserver_types::serde_json::from_slice(
        &std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/real-prints/cameras/core-one-2026-11-27.json"),
        )
        .expect("the committed calibration"),
    )
    .expect("JSON")
}

/// The print's slice with its colour changes made comments.
fn box_slice() -> Vec<u8> {
    slice("two-colour-box-2026-11-28.gcode")
        .split(|byte| *byte == b'\n')
        .map(|line| {
            if line == b"M600" || line == b"M600\r" {
                line.iter()
                    .enumerate()
                    .map(|(at, byte)| if at == 0 { b';' } else { *byte })
                    .collect()
            } else {
                line.to_vec()
            }
        })
        .collect::<Vec<_>>()
        .join(&b'\n')
}

/// A frame moved `by` whole pixels right, its uncovered columns filled from
/// the nearest edge, as a camera knocked sideways shows the same scene.
fn shifted(bytes: &[u8], by: usize) -> Vec<u8> {
    let mut decoded = image::load_from_memory(bytes).expect("a frame").to_rgb8();
    let width = decoded.width() as usize;
    let raw: &mut [u8] = &mut decoded;
    for line in raw.chunks_exact_mut(width * 3) {
        let edge = [line[0], line[1], line[2]];
        line.copy_within(..(width - by) * 3, by * 3);
        for pixel in line[..by * 3].chunks_exact_mut(3) {
            pixel.copy_from_slice(&edge);
        }
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
        .encode_image(&decoded)
        .expect("a frame encodes");
    out
}

/// The job printing at `position`.
fn job_at(journey: &Journey, position: u64) {
    journey.at(position);
}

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

    /// The next check, its job at `position`, and what its harness was
    /// handed: the check before it is let go once the job has moved, and this
    /// one held as it comes.
    async fn next(&mut self, position: u64) -> Value {
        job_at(self.journey, position);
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

/// The situation a check's prompt carried.
fn situation(seen: &Value) -> Value {
    let (prompt, _) = handed(seen);
    block_under(&prompt, "## The situation when this turn began")
}

/// When a check's frame was captured, as its event says.
fn captured_at(seen: &Value) -> Timestamp {
    let (prompt, _) = handed(seen);
    printobserver_types::serde_json::from_value(
        block_under(&prompt, "## The event")["payload"]["frame_captured_at"].clone(),
    )
    .expect("the check's frame was captured at a time")
}

/// Check the camera on `sheet` at bed `z` mm, as the operator does before a
/// print.
async fn checked(server: &Running, sheet: &str, z: f64) -> Value {
    let response = presenting(OPERATOR)
        .get(format!(
            "{}/camera/check?sheet={sheet}&bed_z_mm={z}",
            server.base_url()
        ))
        .send()
        .await
        .expect("the server answers");
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    response.json().await.expect("JSON")
}

/// Start the slice on `sheet` as the operator, its manifest naming
/// `camera_check`, every check it may override overridden; answer the print.
async fn started_under(server: &Running, sheet: &str, camera_check: &Value) -> PrintId {
    let path = printobserver_server::operation("start_print")
        .expect("`start_print` is served")
        .path
        .replace("{print_id}", &PrintId::new().to_string());
    let body = json!({
        "file_name": FILE,
        "manifest": {
            "file_name": FILE,
            "material": "PLA",
            "nozzle_diameter_mm": 0.6,
            "slicer_profile": "0.20mm STRUCTURAL",
            "sheet": sheet,
            "allowed": {},
            "metadata": {},
            "camera_check": camera_check,
        },
        "override_filament_check": true,
        "override_material_check": true,
        "override_sheet_check": true,
        "reason": "the camera was checked on the empty sheet",
        "actor": "operator",
    });
    let answer: Value = presenting(OPERATOR)
        .post(format!("{}{path}", server.base_url()))
        .json(&body)
        .send()
        .await
        .expect("the server answers")
        .json()
        .await
        .expect("JSON");
    assert_eq!(answer["record"]["decision"], "accepted", "{answer:#}");
    answer["record"]["print_id"]
        .as_str()
        .expect("a print")
        .parse()
        .expect("a print id")
}

/// Every event of a print's history, oldest first.
async fn history(server: &Running, print_id: PrintId) -> Vec<Value> {
    let body: Value = presenting(OPERATOR)
        .get(format!(
            "{}/prints/{print_id}/history?limit=1000",
            server.base_url()
        ))
        .send()
        .await
        .expect("the server answers")
        .json()
        .await
        .expect("JSON");
    let mut events = body["events"].as_array().expect("events").clone();
    events.sort_by_key(|event| event["id"].as_str().unwrap_or_default().to_owned());
    events
}

/// The payloads of one kind, oldest first.
fn payloads(events: &[Value], kind: &str) -> Vec<Value> {
    events
        .iter()
        .filter(|event| event["kind"] == kind)
        .map(|event| event["payload"].clone())
        .collect()
}

/// A check's correction's shift, `[dx, dy]`.
fn shift_of(check: &Value) -> [f64; 2] {
    let matrix = &check["correction"]["matrix"];
    [
        matrix[0][2].as_f64().expect("a shift"),
        matrix[1][2].as_f64().expect("a shift"),
    ]
}

/// The server over a journey's state, its camera answering `frames` in turn,
/// a check due every `interval_s` seconds.
async fn serving(journey: &Journey, frames: Vec<Vec<u8>>, interval_s: i64) -> (Running, Camera) {
    let host = ScriptedHost::answering(frames.into_iter().map(Scripted::frame).collect()).await;
    let camera = Camera {
        host,
        calibration: Some(calibration()),
        snapshot: true,
    };
    let started = journey.start(&camera, interval_s, &json!([])).await;
    (started.server, camera)
}

/// Check the camera on the empty sheet at bed Z 30 — its frame `empty` —
/// and start the print naming each check `starting` picks of those made, on
/// `sheet`, with no check of the print due; then stop that server, the job
/// left at `position`. Answers the checks and the print.
async fn checked_and_started(
    journey: &Journey,
    sheet: &str,
    empty: Vec<Vec<u8>>,
    starting: impl Fn(&[Value]) -> Value,
    position: u64,
) -> (Vec<Value>, PrintId) {
    journey.octoprint.reports("Operational", JobScript::idle());
    let count = empty.len();
    let (server, _camera) = serving(journey, empty, 3600).await;
    let mut checks = Vec::new();
    for _ in 0..count {
        checks.push(checked(&server, sheet, 30.0).await);
    }
    let print_id = started_under(&server, sheet, &starting(&checks)).await;
    job_at(journey, position);
    server.stop().await;
    (checks, print_id)
}

/// A print started naming an aligned check of its sheet is shown the
/// three-panel image through that check's correction at each of the checks
/// v0.17.0 showed the plain frame at, the first-layer judgements that found the
/// toolhead still recorded; and a check whose landmarks moved beyond the
/// check's reference is shown the plain frame saying why, with no pause.
#[tokio::test(flavor = "multi_thread")]
async fn a_print_started_under_an_aligned_check_is_drawn_from_its_first_check() {
    let slice = box_slice();
    let journey = Journey::new(INSTALLER, &slice, 0);
    let (made, print_id) = checked_and_started(
        &journey,
        "smooth-pei",
        vec![frame("empty-sheets", "smooth-pei-z030.jpg")],
        |made| made[0]["id"].clone(),
        JUDGED[0].1,
    )
    .await;
    let check = made[0].clone();
    assert_eq!(check["verdict"], "aligned", "{check:#}");
    let mut frames: Vec<Vec<u8>> = JUDGED.iter().map(|(file, _)| frame(CASE, file)).collect();
    let moved = shifted(&frame(CASE, JUDGED[2].0), 40);
    frames.push(moved.clone());
    let mut checks = Checks::holding(&journey);
    let (server, camera) = serving(&journey, frames.clone(), INTERVAL_S).await;
    let url = camera.host.url();

    let spool = tempfile::TempDir::new().expect("a spool directory");
    let index = index_of(&slice, &spool.path().join("index.gcode"));
    let calibrated = calibration_at(&calibration(), &url);
    let mut previous: Option<(Vec<u8>, Timestamp)> = None;
    for (at, (file, position)) in JUDGED.iter().enumerate() {
        let seen = checks.next(*position).await;
        let shown = situation(&seen);
        assert_eq!(shown["image_kind"], "three_panel", "{file}: {shown:#}");
        let (_, image) = handed(&seen);
        assert_eq!(
            image,
            expected_composite(
                &index,
                *position,
                &frames[at],
                previous.as_ref().map(|(bytes, at)| (bytes.as_slice(), *at)),
                &url,
                &calibrated,
                Some(shift_of(&check)),
            ),
            "{file} is drawn through the camera check's correction"
        );
        previous = Some((frames[at].clone(), captured_at(&seen)));
    }
    let events = history(&server, print_id).await;
    let judged: Vec<String> = payloads(&events, "first_layer_alignment_judged")
        .iter()
        .map(|payload| {
            payload["frame_sha256"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        })
        .collect();
    for (file, _) in &JUDGED[..2] {
        assert!(
            judged.contains(&sha256(&frame(CASE, file))),
            "{file}'s first-layer judgement is still recorded: {judged:#?}"
        );
    }
    let started = payloads(&events, "print_started");
    assert_eq!(started[0]["camera_check"], check["id"], "{started:#?}");

    let seen = checks.next(LATER).await;
    let shown = situation(&seen);
    assert_eq!(shown["image_kind"], "whole_frame", "{shown:#}");
    assert_eq!(
        shown["image_fallback"]["code"], "view_refit_rejected",
        "{shown:#}"
    );
    let events = history(&server, print_id).await;
    let changed = payloads(&events, "check_image_changed");
    assert!(
        changed
            .iter()
            .any(|payload| payload["kind"] == "whole_frame"
                && payload["fallback"]["code"] == "view_refit_rejected"
                && payload["frame_sha256"] == sha256(&moved)),
        "the change to the plain frame is noticed, naming why: {changed:#?}"
    );
    assert!(
        !journey
            .octoprint
            .job_commands()
            .iter()
            .any(|command| command == "pause"),
        "a moved camera pauses nothing"
    );
    checks.release();
    server.stop().await;
}

/// A check of a frame as captured and one of a copy shifted 4 px right are
/// both `aligned`, the copy's translation the original's moved by that shift;
/// and a print started naming the copy's check, its frames carrying the same
/// shift, is drawn where the calibration's projection translated by that
/// check's correction puts the plan — not where the projection alone does.
#[tokio::test(flavor = "multi_thread")]
async fn a_shifted_camera_is_drawn_through_the_shift_its_check_found() {
    let slice = box_slice();
    let journey = Journey::new(INSTALLER, &slice, 0);
    let empty = frame("empty-sheets", "textured-pei-z030.jpg");
    let (made, _print_id) = checked_and_started(
        &journey,
        "textured-pei",
        vec![empty.clone(), shifted(&empty, 4)],
        |made| made[1]["id"].clone(),
        JUDGED[0].1,
    )
    .await;
    let (original, copy) = (&made[0], &made[1]);
    for answer in [&original, &copy] {
        assert_eq!(answer["verdict"], "aligned", "{answer:#}");
    }
    let [ox, oy] = shift_of(original);
    let [cx, cy] = shift_of(copy);
    assert!(
        (cx - ox - 4.0).hypot(cy - oy) <= 1.0,
        "the copy's correction is the original's moved 4 px right: {:?} against {:?}",
        [cx, cy],
        [ox, oy]
    );
    let offset = copy["offset_px"].as_f64().expect("an offset");
    assert!(
        (offset - cx.hypot(cy)).abs() <= 1.0,
        "the copy's offset is the length of its translation: {offset} against {:?}",
        [cx, cy]
    );
    assert!(
        cx.hypot(cy) > 1.0,
        "the copy's correction moves the drawing"
    );

    let print_frame = shifted(&frame(CASE, JUDGED[0].0), 4);
    let mut checks = Checks::holding(&journey);
    let (server, camera) = serving(&journey, vec![print_frame.clone()], INTERVAL_S).await;
    let url = camera.host.url();
    let seen = checks.next(JUDGED[0].1).await;
    assert_eq!(situation(&seen)["image_kind"], "three_panel");
    let (_, image) = handed(&seen);
    let spool = tempfile::TempDir::new().expect("a spool directory");
    let index = index_of(&slice, &spool.path().join("index.gcode"));
    let calibrated = calibration_at(&calibration(), &url);
    let drawn = |correction: Option<[f64; 2]>| {
        expected_composite(
            &index,
            JUDGED[0].1,
            &print_frame,
            None,
            &url,
            &calibrated,
            correction,
        )
    };
    assert_eq!(
        image,
        drawn(Some([cx, cy])),
        "the first check is drawn through the copy's correction"
    );
    assert_ne!(
        image,
        drawn(None),
        "the first check is not drawn where the uncorrected projection puts it"
    );
    checks.release();
    server.stop().await;
}
