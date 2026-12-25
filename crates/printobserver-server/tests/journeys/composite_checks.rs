//! Which image a check of a print is shown: the three-panel check image once
//! it can be trusted, and the whole frame with the reason otherwise.
//!
//! The server here is the real composition, configured from each committed
//! install template with the committed camera calibration under `[camera]`:
//! the `OctoPrint` adapter against the scripted `OctoPrint` serving a recorded
//! case's own slice (a plain copy from `printobserver-core`'s fixtures), a
//! scripted camera answering that case's recorded frames (plain copies from
//! `printobserver-panels`' fixtures) in the order they are asked for, and the
//! real supervisor port and `OneHarness` engine with only the paid provider
//! process replaced by this crate's responder over `OneHarness`'s published
//! mock harness. What a check was shown is read where the harness process
//! received it: the image attached to its standard input, and the situation's
//! `image` line in its prompt.
//!
//! A print's first-layer alignment is judged on its checks' own frames, or on
//! a fresh one at the operator's recheck of the camera, so each journey that
//! needs it decided before its checks runs the server once, with no scheduled
//! check due, rechecks the camera there, and starts it again over the same
//! state — where the verdict stands while the print is open — before its
//! checks run.

use core::fmt::Write as _;
use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use printobserver_core::store::Stores;
use printobserver_core::{GcodeIndex, IndexBuilder};
use printobserver_obico::{ObicoVision, ObicoVisionConfig};
use printobserver_octoprint::OctoPrintPrinter;
use printobserver_octoprint::standin::{JobScript, ScriptedOctoPrint};
use printobserver_oneharness::{
    FINDING_REFUSALS, MEASURED_HEADING, SERVER_ESCALATED, UNCONFIRMED_HEADING, finding_refusal,
};
use printobserver_panels::compose::IMAGE_HEIGHT;
use printobserver_panels::occlusion::QUEUED_MOVES;
use printobserver_panels::sheet_edges::DIMMED;
use printobserver_panels::{
    BedPose, CameraCalibration, CheckImage, CheckImageInputs, SheetEdgesInputs,
    compose_check_image, sheet_edges,
};
use printobserver_printer_api::GcodeSink as _;
use printobserver_server::check_images::{NO_EARLIER_FRAME, moved_finding, not_grown_finding};
use printobserver_server::panel_one_clause;
use printobserver_server::{PrintAlignment, Running, Server, ServerConfig};
use printobserver_store_sqlite::SqliteStore;
use printobserver_supervisor_api::MeasuredFinding;
use printobserver_types::serde_json::{Value, json};
use printobserver_types::{PrintId, Timestamp};
use sha2::Digest as _;
use tempfile::TempDir;

use crate::camera_host::{Scripted, ScriptedHost};
use crate::installed_detector::INSTALLERS;
use crate::lean_checks::{
    Requests, answering, configured, copy_tree, handed, is_the_whole_frame_scaled, marked_frame,
    marked_frame_of, scripted_agent,
};
use crate::printer_stop_fixture::{BUSY_PAUSED_FOR_USER, PARKED, STALL};
use crate::world::{OPERATOR, SECRET, committed_skill, presenting};

/// The file the scripted instance runs.
pub(crate) const FILE: &str = "jar-top.gcode";

/// How long a journey waits for something the server does on its own clock.
const PATIENCE: Duration = Duration::from_secs(90);

/// How much of its file a job sends on by while a check waits for the head to
/// move on: more moves than a printer holds queued, in the layer it stood in.
const SENT_ON_BYTES: u64 = 1_600;

/// The recorded case the frames are of.
pub(crate) const PETG: &str = "jar-top-petg-healthy";

/// Its healthy first layer, which the alignment is decided on.
pub(crate) const FIRST_LAYER: &str = "agent-007-obs-121230-p01.3.jpg";

/// Three later frames of it, each a different picture.
pub(crate) const FRAMES: [&str; 3] = [
    "agent-018-obs-123246-p24.5.jpg",
    "agent-027-obs-124858-p38.9.jpg",
    "agent-028-obs-125100-p39.7.jpg",
];

/// The recorded air print: extrusion stopped near Z 2 and the printer went on
/// climbing, printing nothing.
const AIR_PRINT: &str = "petg-spool-jam-air-print";

/// Its parts growing at Z 0.8, which its alignment is decided on too.
const AIR_GROWING: &str = "frame-144430-p01.4.jpg";

/// Its parts at Z 5.8, as they were at Z 2.
const AIR_STOPPED: &str = "frame-162654-p09.8.jpg";

/// The recorded plate of two parts sliced from one model file, which the slice
/// labels as one object.
const BUBBLER: &str = "bubbler-guard-and-pad-pla-healthy";

/// Its frame past the first layer, which its alignment is decided on, and the
/// file position the case records for it.
const BUBBLER_ALIGNING: (&str, u64) = ("agent-005-obs-165325-p01.7.jpg", 81_152);

/// A later frame of it with both parts standing, and its recorded position.
const BUBBLER_CHECKED: (&str, u64) = ("agent-016-obs-170731-p13.8.jpg", 663_077);

/// The repository's root.
fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A recorded case's frame, from the panels crate's plain fixtures.
pub(crate) fn frame(case: &str, file: &str) -> Vec<u8> {
    std::fs::read(
        root()
            .join("crates/printobserver-panels/tests/fixtures/frames")
            .join(case)
            .join(file),
    )
    .expect("the recorded frame is there")
}

/// A recorded case's slice, from the core's plain fixtures.
pub(crate) fn slice(name: &str) -> Vec<u8> {
    std::fs::read(
        root()
            .join("crates/printobserver-core/tests/fixtures/real-prints")
            .join(name),
    )
    .expect("the recorded slice is there")
}

/// The committed calibration's JSON.
pub(crate) fn committed() -> Value {
    printobserver_types::serde_json::from_slice(
        &std::fs::read(root().join("tests/real-prints/cameras/core-one-2026-09-27.json"))
            .expect("the committed calibration"),
    )
    .expect("JSON")
}

/// The committed calibration of the air print's 1280x720 stream.
fn committed_1280x720() -> Value {
    printobserver_types::serde_json::from_slice(
        &std::fs::read(root().join("tests/real-prints/cameras/core-one-2026-09-27-1280x720.json"))
            .expect("the committed calibration"),
    )
    .expect("JSON")
}

/// A slice's index, built by the real builder spooling it under `spool`, as
/// the server spools a print's file.
pub(crate) fn index_of(bytes: &[u8], spool: &Path) -> GcodeIndex {
    let mut builder = IndexBuilder::spooling(spool.to_path_buf()).expect("the spool is writable");
    let _ = builder.take(bytes);
    builder.finish()
}

/// A file position inside the first layer at or above `z`.
pub(crate) fn position_at(index: &GcodeIndex, bytes: usize, z: f64) -> u64 {
    let size = u64::try_from(bytes).expect("a size");
    (0..size)
        .step_by(500)
        .find(|position| {
            index
                .layer_at(*position)
                .and_then(|layer| index.layer_z_mm(layer))
                .is_some_and(|held| held >= z - 1e-6)
        })
        .expect("a layer at that height")
        + 100
}

/// A file position at or past `from` whose layer lays the part itself, or
/// whose layer lays its supports alone, as `part` asks.
pub(crate) fn position_laying(index: &GcodeIndex, bytes: usize, from: u64, part: bool) -> u64 {
    let size = u64::try_from(bytes).expect("a size");
    (from..size)
        .step_by(997)
        .find(|position| {
            index.object_at(*position).is_some()
                && index.layer_at(*position).is_some_and(|layer| {
                    index
                        .layer_toolpath(layer)
                        .is_ok_and(|path| path.carries_object_extrusion() == part)
                })
        })
        .expect("such a layer")
}

/// The committed calibration with its bed moved along the camera's X by 25
/// mm, which puts the printed first layer far past the alignment threshold.
fn moved_calibration(calibration: &Value) -> Value {
    let base = CameraCalibration::from_json(
        &printobserver_types::serde_json::to_vec(calibration).expect("JSON"),
    )
    .expect("the committed calibration is valid");
    let mut translation = base.bed_pose.translation_mm;
    translation[0] += 25.0;
    let moved = base.with_bed_pose(BedPose {
        rotation_rodrigues: base.bed_pose.rotation_rodrigues,
        translation_mm: translation,
    });
    let mut changed = calibration.clone();
    changed["bed_pose"]["translation_mm"] = json!(moved.bed_pose.translation_mm);
    changed
}

/// A frame moved `by` pixels right, its uncovered edge black: what a camera
/// knocked out of place shows, inside every landmark's search radius.
pub(crate) fn shifted(bytes: &[u8], by: u32) -> Vec<u8> {
    let source = image::load_from_memory(bytes).expect("a frame").to_rgb8();
    let moved = image::RgbImage::from_fn(source.width(), source.height(), |x, y| {
        if x < by {
            image::Rgb([0, 0, 0])
        } else {
            *source.get_pixel(x - by, y)
        }
    });
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
        .encode_image(&moved)
        .expect("the frame encodes");
    jpeg
}

/// A frame's SHA-256, lowercase hexadecimal, as the store names one.
pub(crate) fn sha256(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// The three-panel check image of `current` at `position`, drawn through the
/// print's `correction` as the server draws a passed print's, composed here from
/// the index's own answers: the active object at that position, the layer
/// there read from the spool, the nearest object layer below when that layer
/// lays supports alone, `previous`, and panel 1's facts of that layer at that
/// position with the plan's queued moves placing the head.
pub(crate) fn expected_check(
    index: &GcodeIndex,
    position: u64,
    current: &[u8],
    previous: Option<(&[u8], Timestamp)>,
    url: &str,
    calibration: &CameraCalibration,
    correction: Option<[f64; 2]>,
) -> CheckImage {
    let correction = correction
        .map(|shift| printobserver_panels::ViewCorrection::translation(shift, Vec::new()));
    let active_object = index.object_at(position).expect("an object is laid there");
    let layer = index.layer_at(position).expect("a layer there");
    let toolpath = index.layer_toolpath(layer).expect("the spool holds it");
    let below = (!toolpath.carries_object_extrusion()).then(|| {
        index
            .layer_toolpath(
                index
                    .object_layer_at_or_below(layer)
                    .expect("a part layer below"),
            )
            .expect("the spool holds it")
    });
    let facts = index.layer_facts(position, &toolpath);
    let heads = index
        .planned_heads_before(position, QUEUED_MOVES)
        .expect("the spool holds it")
        .map(|heads| heads.trail)
        .unwrap_or_default();
    compose_check_image(&CheckImageInputs {
        current_jpeg: current,
        // Panel 1's label names no time, so the current frame's is not drawn.
        current_at: Timestamp::now(),
        camera_snapshot_url: url,
        previous,
        outlines: index.object_outlines(),
        active_object,
        toolpath: &toolpath,
        object_layer_below: below.as_ref(),
        print_z_mm: index.layer_z_mm(layer).expect("a height"),
        calibration,
        correction: correction.as_ref(),
        file_position_bytes: Some(position),
        facts: facts.as_ref(),
        head_trail_mm: &heads,
        reported_head_mm: None,
    })
    .expect("the composite composes")
}

/// The bytes of [`expected_check`]'s image.
pub(crate) fn expected_composite(
    index: &GcodeIndex,
    position: u64,
    current: &[u8],
    previous: Option<(&[u8], Timestamp)>,
    url: &str,
    calibration: &CameraCalibration,
    correction: Option<[f64; 2]>,
) -> Vec<u8> {
    expected_check(
        index,
        position,
        current,
        previous,
        url,
        calibration,
        correction,
    )
    .jpeg
}

/// What a check's note says of panel 1's text, for the check
/// [`expected_check`] composes with these arguments.
pub(crate) fn panel_one_said(
    index: &GcodeIndex,
    position: u64,
    current: &[u8],
    previous: Option<(&[u8], Timestamp)>,
    url: &str,
    calibration: &CameraCalibration,
    correction: Option<[f64; 2]>,
) -> String {
    panel_one_clause(
        &expected_check(
            index,
            position,
            current,
            previous,
            url,
            calibration,
            correction,
        )
        .text,
    )
}

/// One section of a prompt: the JSON block under its heading.
pub(crate) fn block_under(prompt: &str, heading: &str) -> Value {
    let (_, after) = prompt
        .split_once(heading)
        .unwrap_or_else(|| panic!("the prompt carries no {heading}:\n{prompt}"));
    let (_, block) = after.split_once("```json\n").expect("a block");
    let (text, _) = block.split_once("\n```").expect("the block closes");
    printobserver_types::serde_json::from_str(text).expect("the block is JSON")
}

/// What one check was handed: its event, its situation's image line and
/// frame capture time, and its attached image's bytes.
pub(crate) struct Handed {
    event: Value,
    note: String,
    pub(crate) frame_captured_at: Option<Timestamp>,
    image: Vec<u8>,
}

/// Read what one run's harness process was handed.
pub(crate) fn read_handed(seen: &Value) -> Handed {
    let (prompt, image) = handed(seen);
    let situation = block_under(&prompt, "## The situation when this turn began");
    Handed {
        event: block_under(&prompt, "## The event"),
        note: situation["image"]
            .as_str()
            .unwrap_or_else(|| panic!("the situation says nothing of its image:\n{prompt}"))
            .to_owned(),
        frame_captured_at: printobserver_types::serde_json::from_value(
            situation["frame_captured_at"].clone(),
        )
        .ok(),
        image,
    }
}

/// Where the camera is and what it is calibrated by, for one start.
pub(crate) struct Camera {
    pub(crate) host: ScriptedHost,
    pub(crate) calibration: Option<Value>,
    /// Whether `[camera] snapshot_url` names it; an alert's frame is fetched
    /// from it either way.
    pub(crate) snapshot: bool,
}

/// One server over a journey's state, and what watches it.
pub(crate) struct Started {
    pub(crate) server: Running,
    pub(crate) requests: Arc<Requests>,
}

/// One journey: its state, its scripted instance, and its slice.
pub(crate) struct Journey {
    pub(crate) root: TempDir,
    pub(crate) octoprint: ScriptedOctoPrint,
    size: i64,
    installer: &'static str,
    /// The store the last server started over, kept so the next start opens
    /// the state directory only once that server has released it.
    store: Mutex<Option<Arc<SqliteStore>>>,
}

impl Journey {
    /// A journey over `installer`'s template, the scripted instance running
    /// `bytes` at `position`.
    pub(crate) fn new(installer: &'static str, bytes: &[u8], position: u64) -> Self {
        let root = TempDir::new().expect("a journey's own root");
        copy_tree(
            committed_skill().parent().expect("the skill's directory"),
            &root
                .path()
                .join("state")
                .join("skills")
                .join("printobserver"),
        );
        let octoprint = ScriptedOctoPrint::start();
        octoprint.holds_file(FILE, bytes.to_vec(), 1_000.0);
        let size = i64::try_from(bytes.len()).expect("a file's size");
        let journey = Self {
            root,
            octoprint,
            size,
            installer,
            store: Mutex::new(None),
        };
        journey.at(position);
        journey
    }

    /// The job reports `position`.
    pub(crate) fn at(&self, position: u64) {
        self.octoprint.reports(
            "Printing",
            JobScript::printing(
                FILE,
                self.size,
                i64::try_from(position).expect("a position"),
                600,
            ),
        );
    }

    /// The record of the print's checked frames, once a check wrote one.
    pub(crate) fn checked_frames(&self, print_id: PrintId) -> Option<String> {
        std::fs::read_to_string(
            self.root
                .path()
                .join("state/checked-frames")
                .join(format!("{print_id}.json")),
        )
        .ok()
    }

    /// Wait until a check's frame has been measured, which is when it is
    /// written down beside the ones `before` it: a job moved on sooner is
    /// measured where it had not been as its frame was taken.
    pub(crate) async fn measures_after(&self, print_id: PrintId, before: Option<&str>) {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while self.checked_frames(print_id).as_deref() == before {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{}: the check's frame was never measured",
                self.installer
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Send the job on from `position`, as a printing job sends on while a
    /// check waits for the head to move on, and wait until its camera `host`
    /// has been asked for `frames` frames. It is sent on once and to one
    /// place, so the second frame is measured there however slow the host is.
    pub(crate) async fn sends_on(&self, position: u64, host: &ScriptedHost, frames: usize) {
        self.at(position + SENT_ON_BYTES);
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while host.exchanges().len() < frames {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{}: the camera was asked for {} of {frames} frames",
                self.installer,
                host.exchanges().len()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Start the server, checking every `interval_s` seconds, its camera
    /// `camera` and its agent issuing `actions` in each turn.
    pub(crate) async fn start(&self, camera: &Camera, interval_s: i64, actions: &Value) -> Started {
        let path = configured(
            self.installer,
            &self.root,
            &self.octoprint,
            &camera.host.url(),
            interval_s,
        );
        if !camera.snapshot {
            let mut document: toml::Value =
                toml::from_str(&std::fs::read_to_string(&path).expect("the configuration"))
                    .expect("a document");
            document["camera"]
                .as_table_mut()
                .expect("a camera table")
                .remove("snapshot_url");
            std::fs::write(&path, toml::to_string(&document).expect("it renders"))
                .expect("the configuration is writable");
        }
        if let Some(calibration) = &camera.calibration {
            let mut written = calibration.clone();
            written["camera_snapshot_url"] = Value::String(camera.host.url());
            let file = self.root.path().join("calibration.json");
            std::fs::write(
                &file,
                printobserver_types::serde_json::to_vec(&written).expect("JSON"),
            )
            .expect("the calibration is writable");
            let mut document: toml::Value =
                toml::from_str(&std::fs::read_to_string(&path).expect("the configuration"))
                    .expect("a document");
            crate::world::set(
                &mut document,
                "camera.calibration",
                toml::Value::String(file.display().to_string()),
            );
            std::fs::write(&path, toml::to_string(&document).expect("it renders"))
                .expect("the configuration is writable");
        }
        let mut config = ServerConfig::load(&path)
            .unwrap_or_else(|error| panic!("{}'s configuration reads: {error}", self.installer));
        // The watch's poll is a minimum of five seconds in a file; the
        // alignment it decides is the same at any poll.
        config.printer_poll = Duration::from_millis(200);
        let (agent, requests) = scripted_agent(
            &config,
            self.root.path(),
            &[answering("continue", "the part is where its plan is")],
            actions,
        );
        let server = Server::start_with(
            config.clone(),
            printobserver_server::Ports {
                printer: Arc::new(OctoPrintPrinter::new(config.octoprint.clone())),
                stores: Stores::of(self.store(&config.state_dir).await),
                vision: Arc::new(ObicoVision::new(ObicoVisionConfig::default()).expect("built")),
                agent: Arc::new(agent) as Arc<dyn printobserver_supervisor_api::SupervisorPort>,
            },
        )
        .await
        .unwrap_or_else(|error| panic!("{}'s server starts: {error}", self.installer));
        Started { server, requests }
    }

    /// The store a start serves over, opened only once every server started
    /// before it has released its own.
    ///
    /// A stopped server's detached work — a turn, a blocking write — can hold
    /// its store after `stop` returns. The last connection to a write-ahead-log
    /// database takes an exclusive lock while it closes, and `SQLite` documents
    /// that a connection opening the database meanwhile may be answered
    /// `SQLITE_BUSY` whatever its busy timeout. So the journey waits until it
    /// holds the earlier store's last handle, and closes it here, before the
    /// next open.
    async fn store(&self, state_dir: &Path) -> Arc<SqliteStore> {
        let earlier = self
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(earlier) = earlier {
            let deadline = tokio::time::Instant::now() + PATIENCE;
            while Arc::strong_count(&earlier) > 1 {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "{}: a stopped server still holds its store",
                    self.installer
                );
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            // The last handle: the store's connections close here.
            drop(earlier);
        }
        let store = Arc::new(SqliteStore::open(state_dir).expect("the store opens"));
        *self.store.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&store));
        store
    }

    /// What each run's harness process was handed, in order.
    pub(crate) fn seen(&self) -> Vec<Value> {
        let text =
            std::fs::read_to_string(self.root.path().join("seen.json.lines")).unwrap_or_default();
        // A run's line is appended whole, but a read can land part-way through
        // the append: the last line is set aside until it ends.
        let finished = text.rfind('\n').map_or("", |end| &text[..end]);
        finished
            .lines()
            .map(|line| printobserver_types::serde_json::from_str(line).expect("a document"))
            .collect()
    }

    /// Wait until `count` runs have been handed their prompt.
    pub(crate) async fn runs(&self, count: usize) -> Vec<Value> {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let seen = self.seen();
            if seen.len() >= count {
                return seen;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{}: {} of {count} checks ran",
                self.installer,
                seen.len()
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// The print the scripted job is, once the server has adopted it.
pub(crate) async fn adopted(server: &Running) -> PrintId {
    let client = presenting(OPERATOR);
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let body: Value = client
            .get(format!("{}/prints", server.base_url()))
            .send()
            .await
            .expect("the server answers")
            .json()
            .await
            .expect("JSON");
        if let Some(active) = body["active"].as_str() {
            return active.parse().expect("a print id");
        }
        assert!(tokio::time::Instant::now() < deadline, "no job was adopted");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The digest of the frame `event` arrived with, read from the event as the
/// print's history holds it: a prompt shows the event by its identifier and
/// names no image, which the turn is handed or the situation says it was not.
async fn stored_digest(server: &Running, print_id: PrintId, event: &Value) -> Value {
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
    let stored = body["events"]
        .as_array()
        .expect("a history answers its events")
        .iter()
        .find(|stored| stored["id"] == event["id"])
        .unwrap_or_else(|| panic!("the shown event is not in the history: {event}"));
    assert!(
        event.get("image").is_none(),
        "the prompt shows the event's image, which the turn is handed: {event}"
    );
    stored["image"]["sha256"].clone()
}

/// Judge a print's camera again as the operator, on a fresh frame, and answer
/// the alignment that left.
async fn decided(server: &Running, print_id: PrintId) -> PrintAlignment {
    let response = presenting(OPERATOR)
        .post(crate::aligning::recheck_url(server, print_id))
        .json(&json!({ "actor": "operator", "reason": "the first layer is down" }))
        .send()
        .await
        .expect("the server answers");
    assert_eq!(
        response.status(),
        reqwest::StatusCode::OK,
        "{}",
        response.text().await.unwrap_or_default()
    );
    server.print_alignment(print_id)
}

/// Post one failure alert about the running job, its frame the camera's, as
/// Obico does.
pub(crate) async fn alert(server: &Running, camera_url: &str) {
    let mut alert = crate::world::failure_alert(4211, camera_url);
    alert["print"]["filename"] = json!(FILE);
    let status = reqwest::Client::new()
        .post(format!("{}?token={SECRET}", server.ingress_url()))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(alert.to_string())
        .send()
        .await
        .expect("the ingress answers")
        .status();
    assert_eq!(status, reqwest::StatusCode::ACCEPTED);
}

/// When the frame of a check's or a look's event was captured, as its payload
/// says.
fn captured_at(event: &Value) -> Timestamp {
    printobserver_types::serde_json::from_value(event["payload"]["frame_captured_at"].clone())
        .expect("the event says when its frame was captured")
}

/// Decide a print's alignment over `first_layer` at `position` with no check
/// due, by the operator's recheck of the camera, then answer the print and its
/// verdict.
pub(crate) async fn aligned(
    journey: &Journey,
    calibration: &Value,
    first_layer: Vec<u8>,
    position: u64,
) -> (PrintId, PrintAlignment) {
    journey.at(position);
    let deciding = Camera {
        host: ScriptedHost::answering(vec![Scripted::frame(first_layer)]).await,
        calibration: Some(calibration.clone()),
        snapshot: true,
    };
    let started = journey.start(&deciding, 3600, &json!([])).await;
    let print_id = adopted(&started.server).await;
    let verdict = decided(&started.server, print_id).await;
    started.server.stop().await;
    (print_id, verdict)
}

/// The committed calibration, its stream the camera at `url`, as the server
/// holds it.
pub(crate) fn calibration_at(calibration: &Value, url: &str) -> CameraCalibration {
    let mut calibrated = calibration.clone();
    calibrated["camera_snapshot_url"] = Value::String(url.to_owned());
    CameraCalibration::from_json(
        &printobserver_types::serde_json::to_vec(&calibrated).expect("JSON"),
    )
    .expect("the committed calibration is valid")
}

/// Where a journey's print stands in its slice.
struct Plan<'a> {
    index: &'a GcodeIndex,
    position: u64,
    /// The correction the print's pass put in force.
    correction: Option<[f64; 2]>,
}

/// The correction a passed verdict put in force.
const fn correction_of(verdict: &PrintAlignment) -> Option<[f64; 2]> {
    match verdict {
        PrintAlignment::Passed { correction_px, .. } => Some(*correction_px),
        _ => None,
    }
}

/// That a check's note tells the turn panel 1's layer, its height and how
/// far through it the job is, as the plan has them at the check's position;
/// what is still to print; how much the head or gantry hides wherever it is; and what
/// each colour drawn means, which the image itself does not say.
fn told_panel_one(plan: &Plan<'_>, said: &str, installer: &str) {
    let facts = plan
        .index
        .layer_facts(
            plan.position,
            &plan
                .index
                .layer_toolpath(plan.index.layer_at(plan.position).expect("a layer"))
                .expect("the spool holds it"),
        )
        .expect("the plan has facts of the layer");
    // A file planning no colour change expects no colour: its sliced colour
    // says nothing of the spool loaded.
    let colour = facts.expected_colour.as_deref().map_or_else(
        || "no colour expected".to_owned(),
        |colour| format!("expect {colour}"),
    );
    assert!(
        said.starts_with(&format!(
            "; panel 1: layer {}/{}, Z {:.2} mm, {colour}; ",
            facts.number, facts.count, facts.z_mm
        )) && said.contains("% sent by length, bold: ")
            && said.contains("; to print, grey: ")
            && said.contains("head/gantry")
            && said.contains(
                "; colours, sent: red wall, blue sparse infill, yellow solid infill, orange top \
                 solid, magenta bridge, cyan support, green overhang; thin grey: to print; \
                 dashed: hidden"
            ),
        "{installer}: the turn is told panel 1's layer, how far through it the job is, what \
         is hidden and what each colour means: {said}"
    );
}

/// The print's first scheduled check, held open until it is read so no further
/// check moves the print's previous frame along, and a look the operator takes
/// while it is: answers when the check's frame was captured.
///
/// The look is the operator's because a turn handed a check's image is allowed
/// none: it decides on the image in hand.
async fn scheduled_check_and_look(
    journey: &Journey,
    plan: &Plan<'_>,
    calibration: &Value,
    frames: &[Vec<u8>; 3],
    print_id: PrintId,
) -> Timestamp {
    let installer = journey.installer;
    journey.at(plan.position);
    let hold = journey.root.path().join("hold");
    std::fs::write(&hold, b"").expect("the hold is writable");
    let checking = Camera {
        host: ScriptedHost::answering(vec![
            Scripted::frame(frames[0].clone()),
            Scripted::frame(frames[1].clone()),
        ])
        .await,
        calibration: Some(calibration.clone()),
        snapshot: true,
    };
    let url = checking.host.url();
    let calibrated = calibration_at(calibration, &url);
    let started = journey.start(&checking, 1, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id, "{installer}");
    let seen = journey.runs(1).await;
    let scheduled = read_handed(&seen[0]);
    assert_eq!(
        scheduled.event["kind"], "periodic_observation",
        "{installer}"
    );
    assert_eq!(
        stored_digest(&started.server, print_id, &scheduled.event).await,
        json!(sha256(&frames[0])),
        "{installer}: the scheduled check's frame is the one taken before its turn"
    );
    let decoded = image::load_from_memory(&scheduled.image)
        .expect("an image")
        .to_rgb8();
    assert_eq!(decoded.dimensions(), (1024, IMAGE_HEIGHT), "{installer}");
    let expected = expected_check(
        plan.index,
        plan.position,
        &frames[0],
        None,
        &url,
        &calibrated,
        plan.correction,
    );
    assert_eq!(
        scheduled.image, expected.jpeg,
        "{installer}: the scheduled check is its own frame composed at the job's position, panel 3 the first check's placeholder"
    );
    let scheduled_at = captured_at(&scheduled.event);
    let said = panel_one_clause(&expected.text);
    told_panel_one(plan, &said, installer);
    assert_eq!(
        scheduled.note,
        format!(
            "the three-panel check image, 1024x{IMAGE_HEIGHT}: panel 1 this check's frame, captured \
             {scheduled_at}, with this layer's planned toolpath drawn, panel 2 a close-up of \
             the part with nothing drawn, so any colour in it is plastic, {NO_EARLIER_FRAME}; the camera holds still and the \
             drawing follows the bed, so a part off its drawn walls in panel 1 has moved unless \
             strongly shown otherwise; no later frame undoes that{said}"
        ),
        "{installer}: the check's note names its own frame and when it was captured"
    );
    assert!(
        !scheduled.note.contains("separate pieces"),
        "{installer}: a file of one piece, labelled as one object, says nothing of pieces"
    );

    let look = &operator_look(&started.server, print_id).await;
    assert_eq!(
        look["event"]["image"]["sha256"],
        json!(sha256(&frames[1])),
        "{installer}"
    );
    let looked = std::fs::read(look["image_path"].as_str().expect("a path"))
        .expect("the look's image is readable");
    let expected = expected_check(
        plan.index,
        plan.position,
        &frames[1],
        Some((&frames[0], scheduled_at)),
        &url,
        &calibrated,
        plan.correction,
    );
    assert_eq!(
        looked, expected.jpeg,
        "{installer}: the look is its own frame composed, the last check's frame as panel 3"
    );
    let said = panel_one_clause(&expected.text);
    assert_eq!(
        look["image_note"],
        json!(format!(
            "the three-panel check image, 1024x{IMAGE_HEIGHT}: panel 1 this layer's planned toolpath \
             drawn on the frame, panel 2 a close-up of the part with nothing drawn, so any colour \
             in it is plastic, panel 3 the previous check's \
             frame{said}"
        )),
        "{installer}: {look}"
    );
    started.server.stop().await;
    std::fs::remove_file(&hold).expect("the hold is removable");
    scheduled_at
}

/// The look the operator takes at one print, as the server answers it.
async fn operator_look(server: &Running, print_id: PrintId) -> Value {
    presenting(OPERATOR)
        .get(format!("{}/prints/{print_id}/look", server.base_url()))
        .send()
        .await
        .expect("the server answers")
        .json()
        .await
        .expect("JSON")
}

/// An alert's check after a restart, its frame the third: composed with the
/// first check's frame, captured at `scheduled_at`, as the previous.
async fn alert_check_after_a_restart(
    journey: &Journey,
    plan: &Plan<'_>,
    calibration: &Value,
    frames: &[Vec<u8>; 3],
    (print_id, scheduled_at): (PrintId, Timestamp),
) {
    let installer = journey.installer;
    journey.at(plan.position);
    let alerting = Camera {
        host: ScriptedHost::answering(vec![Scripted::frame(frames[2].clone())]).await,
        calibration: Some(calibration.clone()),
        snapshot: true,
    };
    let url = alerting.host.url();
    let started = journey.start(&alerting, 3600, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id, "{installer}");
    alert(&started.server, &url).await;
    let seen = journey.runs(2).await;
    let alerted = read_handed(&seen[1]);
    assert_eq!(alerted.event["kind"], "obico_failure_alert", "{installer}");
    assert_eq!(
        stored_digest(&started.server, print_id, &alerted.event).await,
        json!(sha256(&frames[2])),
        "{installer}: the alert's check is shown the alert's own frame"
    );
    assert_eq!(
        alerted.image,
        expected_composite(
            plan.index,
            plan.position,
            &frames[2],
            Some((&frames[0], scheduled_at)),
            &url,
            &calibration_at(calibration, &url),
            plan.correction,
        ),
        "{installer}: the alert's check draws the part layer below its support-only layer, the scheduled check's frame as panel 3"
    );
    let alerted_at = alerted
        .frame_captured_at
        .expect("the alert's situation says when its frame was captured");
    let said = panel_one_said(
        plan.index,
        plan.position,
        &frames[2],
        Some((&frames[0], scheduled_at)),
        &url,
        &calibration_at(calibration, &url),
        plan.correction,
    );
    assert_eq!(
        alerted.note,
        format!(
            "the three-panel check image, 1024x{IMAGE_HEIGHT}: panel 1 this check's frame, captured \
             {alerted_at}, with this layer's planned toolpath drawn, panel 2 a close-up of the \
             part with nothing drawn, so any colour in it is plastic, panel 3 the last check's frame, captured {scheduled_at}; the camera holds \
             still and the drawing follows the bed, so a part off its drawn walls in panel 1, or \
             moved since panel 3, has moved unless strongly shown otherwise; no later frame \
             undoes that{said}; panel 1 is the printer's camera's own frame, taken as the \
             detector's alert arrived, not the detector's picture"
        ),
        "{installer}: the alert's check names its own frame and the previous one, with when each was captured"
    );
    assert_eq!(
        started.requests.all().len(),
        1,
        "{installer}: the restarted port built the alert's run alone"
    );
    started.server.stop().await;
}

/// A print whose alignment passed is shown the three-panel image at every
/// check: its first scheduled check composed of its own frame at the job's
/// position with an empty panel 3; the operator's look during it composed of
/// the look's frame with that check's frame as the previous; and an alert's
/// check, on a layer laying supports alone, composed of the alert's frame with
/// the part layer below in grey and that scheduled check's frame as the
/// previous — the record of which stands through a restart.
#[tokio::test(flavor = "multi_thread")]
async fn a_print_whose_alignment_passed_is_shown_the_three_panel_image() {
    let bytes = slice("jar-top-petg.gcode");
    let calibration = committed();
    let frames = FRAMES.map(|file| frame(PETG, file));
    for installer in INSTALLERS {
        let spool = TempDir::new().expect("a spool directory");
        let index = index_of(&bytes, &spool.path().join("index.gcode"));
        let past_first = position_at(&index, bytes.len(), 0.6);
        let mut walls = Plan {
            index: &index,
            position: position_laying(
                &index,
                bytes.len(),
                position_at(&index, bytes.len(), 5.0),
                true,
            ),
            correction: None,
        };
        let mut supports = Plan {
            index: &index,
            position: position_laying(&index, bytes.len(), past_first, false),
            correction: None,
        };
        let journey = Journey::new(installer, &bytes, past_first);
        let (print_id, verdict) =
            aligned(&journey, &calibration, frame(PETG, FIRST_LAYER), past_first).await;
        assert!(
            matches!(verdict, PrintAlignment::Passed { .. }),
            "{installer}: the healthy first layer did not pass: {verdict:?}"
        );
        walls.correction = correction_of(&verdict);
        supports.correction = correction_of(&verdict);
        let scheduled_at =
            scheduled_check_and_look(&journey, &walls, &calibration, &frames, print_id).await;
        alert_check_after_a_restart(
            &journey,
            &supports,
            &calibration,
            &frames,
            (print_id, scheduled_at),
        )
        .await;
    }
}

/// A print whose file stands a second piece on the bed inside its one labelled
/// object: every check is told how many pieces the plan has and that one the head
/// covered at the last check is not new. The facts name one object and a later
/// layer may draw nothing of the second, so without it a check once took the
/// piece, coming out from under the head, for debris and paused a healthy print.
/// Once the first layer that count is read from cannot be read back, the check is
/// shown the whole frame and told so instead.
#[tokio::test(flavor = "multi_thread")]
async fn a_check_of_two_pieces_labelled_as_one_object_is_told_both_are_planned() {
    let bytes = include_bytes!("../fixtures/real-prints/bubbler-guard-and-pad.gcode");
    let calibration = committed();
    let spool = TempDir::new().expect("a spool directory");
    let index = index_of(bytes, &spool.path().join("index.gcode"));
    assert_eq!(index.object_outlines().len(), 1, "one labelled object");
    let journey = Journey::new(INSTALLERS[0], bytes, BUBBLER_ALIGNING.1);
    let (print_id, verdict) = aligned(
        &journey,
        &calibration,
        frame(BUBBLER, BUBBLER_ALIGNING.0),
        BUBBLER_ALIGNING.1,
    )
    .await;
    assert!(
        matches!(verdict, PrintAlignment::Passed { .. }),
        "{verdict:?}"
    );
    journey.at(BUBBLER_CHECKED.1);
    let camera = async || Camera {
        host: ScriptedHost::answering(vec![Scripted::frame(frame(BUBBLER, BUBBLER_CHECKED.0))])
            .await,
        calibration: Some(calibration.clone()),
        snapshot: true,
    };
    let hold = journey.root.path().join("hold");
    std::fs::write(&hold, b"").expect("the hold is writable");
    let watching = camera().await;
    let started = journey.start(&watching, 1, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id);
    let checked = read_handed(&journey.runs(1).await[0]);
    std::fs::remove_file(&hold).expect("the hold is removable");
    assert!(
        checked.note.ends_with(
            "; the plan stands 2 separate pieces on the bed, whatever objects the facts list; \
             this layer may draw little of one, and one the head covered in panel 3 is not new"
        ),
        "{}",
        checked.note
    );
    started.server.stop().await;

    // Letting the held check go lets further ones run until the server stops.
    let already = journey.runs(1).await.len();
    spool_unwritable(&journey.root.path().join("state"), print_id);
    let watching = camera().await;
    let started = journey.start(&watching, 1, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id);
    let unread = read_handed(&journey.runs(already + 1).await[already]);
    assert!(
        unread
            .note
            .contains("the layer's planned toolpath could not be read from the print's spool")
            && !unread.note.contains("separate pieces"),
        "{}",
        unread.note
    );
    started.server.stop().await;
}

/// The detector's picture of an alert: 1280x720 of the camera's 1920x1080
/// stream, as Obico's is, which no calibration of the stream composes.
const DETECTOR_PICTURE: (u32, u32) = (1280, 720);

/// One alert about the print, its picture the detector's own at `picture_url`,
/// with the camera answering `camera`; answers what its check was handed.
async fn alert_with_detector_picture(
    journey: &Journey,
    calibration: &Value,
    camera: Scripted,
    picture_url: &str,
    (print_id, runs): (PrintId, usize),
) -> (Handed, String, Value) {
    let installer = journey.installer;
    let alerting = Camera {
        host: ScriptedHost::answering(vec![camera]).await,
        calibration: Some(calibration.clone()),
        snapshot: true,
    };
    let url = alerting.host.url();
    let started = journey.start(&alerting, 3600, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id, "{installer}");
    alert(&started.server, picture_url).await;
    let seen = journey.runs(runs).await;
    let alerted = read_handed(&seen[runs - 1]);
    let digest = stored_digest(&started.server, print_id, &alerted.event).await;
    started.server.stop().await;
    assert_eq!(alerted.event["kind"], "obico_failure_alert", "{installer}");
    (alerted, url, digest)
}

/// What every whole frame's line opens with: that no plan is drawn on it.
const WHOLE_FRAME_SAID: &str = "the whole camera frame, scaled to fit 1280x720 and uncropped, with no plan drawn on it, because ";

/// A detector's alert on a print whose alignment passed is shown the
/// three-panel image of the server's own camera frame, taken as the alert
/// arrived, whatever the detector's picture is: Obico's is 1280x720 of a
/// 1920x1080 stream, which no calibration of that stream composes. The event
/// keeps the detector's picture, and the image line says panel 1 is the
/// camera's frame and when it was captured. Where the camera gives no frame,
/// the check is shown the detector's picture whole, saying why; and the next
/// alert the camera answers is composed again, that picture no check's panel 3.
#[tokio::test(flavor = "multi_thread")]
async fn an_alert_is_shown_the_cameras_own_frame_composed_whatever_the_detectors_picture() {
    let bytes = slice("jar-top-petg.gcode");
    let calibration = committed();
    let camera_frame = frame(PETG, FRAMES[1]);
    let picture = marked_frame_of(DETECTOR_PICTURE);
    for installer in INSTALLERS {
        let spool = TempDir::new().expect("a spool directory");
        let index = index_of(&bytes, &spool.path().join("index.gcode"));
        let past_first = position_at(&index, bytes.len(), 0.6);
        let walls = laying_walls(&index, bytes.len());
        let journey = Journey::new(installer, &bytes, past_first);
        let (print_id, verdict) =
            aligned(&journey, &calibration, frame(PETG, FIRST_LAYER), past_first).await;
        assert!(
            passed(&verdict),
            "{installer}: the healthy first layer did not pass: {verdict:?}"
        );
        journey.at(walls);
        let detector = ScriptedHost::answering(vec![Scripted::frame(picture.clone())]).await;

        let (alerted, url, digest) = alert_with_detector_picture(
            &journey,
            &calibration,
            Scripted::frame(camera_frame.clone()),
            &detector.url(),
            (print_id, 1),
        )
        .await;
        assert_eq!(
            digest,
            json!(sha256(&picture)),
            "{installer}: the alert's event keeps the detector's own picture"
        );
        assert_eq!(
            alerted.image,
            expected_composite(
                &index,
                walls,
                &camera_frame,
                None,
                &url,
                &calibration_at(&calibration, &url),
                correction_of(&verdict),
            ),
            "{installer}: the alert's check is the three-panel image of the camera's own frame"
        );
        let captured = alerted
            .frame_captured_at
            .expect("the alert's situation says when its frame was captured");
        let said = panel_one_said(
            &index,
            walls,
            &camera_frame,
            None,
            &url,
            &calibration_at(&calibration, &url),
            correction_of(&verdict),
        );
        assert_eq!(
            alerted.note,
            format!(
                "the three-panel check image, 1024x{IMAGE_HEIGHT}: panel 1 this check's frame, captured \
                 {captured}, with this layer's planned toolpath drawn, panel 2 a close-up of the \
                 part with nothing drawn, so any colour in it is plastic, {NO_EARLIER_FRAME}; the camera holds still and the \
                 drawing follows the bed, so a part off its drawn walls in panel 1 has moved \
                 unless strongly shown otherwise; no later frame undoes that{said}; panel 1 is the printer's camera's own frame, taken as the detector's \
                 alert arrived, not the detector's picture"
            ),
            "{installer}: the alert's image line names the camera's frame and when it was captured"
        );

        let (fallen_back, _, _) = alert_with_detector_picture(
            &journey,
            &calibration,
            Scripted::refusing("404 Not Found", "no such stream"),
            &detector.url(),
            (print_id, 2),
        )
        .await;
        is_the_whole_frame_scaled(
            &fallen_back.image,
            &format!("{installer}: an alert the camera gave no frame for"),
        );
        assert!(
            fallen_back.note.starts_with(WHOLE_FRAME_SAID)
                && fallen_back.note.contains("resolution")
                && fallen_back.note.contains(
                    "; the detector's own picture, because the camera gave no frame of its own \
                     as the alert arrived: "
                ),
            "{installer}: the alert's check is shown the detector's picture whole, saying why: {}",
            fallen_back.note
        );

        // The detector's picture that check was shown is no later check's
        // panel 3: of another size than the camera's frames, it would have the
        // composer refuse every check after it.
        alert_after_a_detector_picture(
            &journey,
            &calibration,
            (&index, walls),
            (&camera_frame, captured),
            (print_id, &verdict, &detector.url()),
        )
        .await;
    }
}

/// The third alert of [`an_alert_is_shown_the_cameras_own_frame_composed_whatever_the_detectors_picture`],
/// after one shown the detector's picture: composed of the camera's frame, panel 3
/// the camera's own last frame, `last`, rather than that picture.
async fn alert_after_a_detector_picture(
    journey: &Journey,
    calibration: &Value,
    (index, walls): (&GcodeIndex, u64),
    last: (&[u8], Timestamp),
    (print_id, verdict, picture_url): (PrintId, &PrintAlignment, &str),
) {
    let installer = journey.installer;
    let later_frame = frame(PETG, FRAMES[2]);
    let (recovered, later_url, _) = alert_with_detector_picture(
        journey,
        calibration,
        Scripted::frame(later_frame.clone()),
        picture_url,
        (print_id, 3),
    )
    .await;
    assert_eq!(
        recovered.image,
        expected_composite(
            index,
            walls,
            &later_frame,
            Some(last),
            &later_url,
            &calibration_at(calibration, &later_url),
            correction_of(verdict),
        ),
        "{installer}: the next alert's check is composed, panel 3 the camera's own last frame rather than the detector's picture: {}",
        recovered.note
    );
}

/// One reason a check is shown the whole frame, and how a journey brings it
/// about.
struct WholeFrameCase {
    /// What the case is.
    name: &'static str,
    /// The slice the job runs.
    slice: &'static str,
    /// The calibration configured, when one is.
    calibration: Option<fn(&Value) -> Value>,
    /// What the alignment is decided over before any check — a recorded
    /// case's first-layer frame, at a position of the slice — and the verdict
    /// it must reach; none when no alignment is decided first.
    aligned_over: Option<Aligned>,
    /// Where the job stands when the check runs, from the slice's index.
    position: fn(&GcodeIndex, usize) -> u64,
    /// The frame the camera answers the check with.
    frame: fn() -> Vec<u8>,
    /// What the image line must say beside the whole frame.
    says: &'static str,
    /// The size the frame is shown at, and whether it is the marked frame,
    /// which a check shown it whole keeps a mark in every corner of.
    shown: ((u32, u32), bool),
    /// What the image line begins with.
    shown_as: &'static str,
    /// What is done to the state directory, once the print is known, before
    /// the check runs.
    before_check: Option<fn(&Path, PrintId)>,
    /// Whether the check is an alert's rather than a scheduled one.
    by_alert: bool,
    /// Whether `[camera] snapshot_url` is configured.
    snapshot: bool,
}

/// The whole frame's line, and every other field a case leaves as it is.
const WHOLE: WholeFrameCase = WholeFrameCase {
    name: "",
    slice: "jar-top-petg.gcode",
    calibration: Some(as_committed),
    aligned_over: None,
    position: laying_walls,
    frame: marked_frame,
    says: "",
    shown: ((1280, 720), true),
    shown_as: "the whole camera frame, scaled to fit 1280x720",
    before_check: None,
    by_alert: false,
    snapshot: true,
};

/// A slice labelling one object and no layer.
const NO_LAYERS: &[u8] = b"G90\nM83\nM486 S0\nG1 X10 Y10\nG1 X60 Y10 E2\nG1 X60 Y60 E2\nM486 S-1\n";

/// Stand a directory where the print's spool is written, so the restarted
/// server's index of it has no spool to read a layer's toolpath from.
fn spool_unwritable(state: &Path, print_id: PrintId) {
    let spool = state.join("gcode-spool").join(format!("{print_id}.gcode"));
    let _ = std::fs::remove_file(&spool);
    std::fs::create_dir_all(&spool).expect("a directory where the spool goes");
}

/// Stand a file where check images are written, so none can be: in place of
/// the directory the deciding run's recheck wrote its image into.
fn check_images_unwritable(state: &Path, _: PrintId) {
    let _ = std::fs::remove_dir_all(state.join(printobserver_server::CHECK_IMAGES_DIRECTORY));
    std::fs::write(
        state.join(printobserver_server::CHECK_IMAGES_DIRECTORY),
        b"",
    )
    .expect("a file where check images go");
}

/// What a case's alignment is decided over, and the verdict it must reach.
struct Aligned {
    case: &'static str,
    frame: &'static str,
    at: fn(&GcodeIndex, usize) -> u64,
    reaches: fn(&PrintAlignment) -> bool,
}

/// Whether a verdict passed.
const fn passed(verdict: &PrintAlignment) -> bool {
    matches!(verdict, PrintAlignment::Passed { .. })
}

/// Whether a verdict failed.
const fn failed(verdict: &PrintAlignment) -> bool {
    matches!(verdict, PrintAlignment::Failed { .. })
}

/// Whether a verdict is still pending, judged again on a later frame.
const fn pending(verdict: &PrintAlignment) -> bool {
    matches!(verdict, PrintAlignment::Pending)
}

/// Whether a verdict is unavailable.
const fn unavailable(verdict: &PrintAlignment) -> bool {
    matches!(verdict, PrintAlignment::Unavailable)
}

/// The healthy first layer of the PETG jar top, just past it.
const PETG_FIRST_LAYER: fn(fn(&PrintAlignment) -> bool) -> Aligned = |reaches| Aligned {
    case: PETG,
    frame: FIRST_LAYER,
    at: past_first_layer,
    reaches,
};

/// The committed calibration, as it is.
fn as_committed(calibration: &Value) -> Value {
    calibration.clone()
}

/// The position just past the slice's first layer.
fn past_first_layer(index: &GcodeIndex, bytes: usize) -> u64 {
    position_at(index, bytes, 0.6)
}

/// A position inside the slice's first object layer, before it is down.
fn before_first_layer_is_down(index: &GcodeIndex, _: usize) -> u64 {
    index.first_object_layer().expect("a first layer").1 - 50
}

/// A position laying the part, above the first layer.
fn laying_walls(index: &GcodeIndex, bytes: usize) -> u64 {
    position_laying(index, bytes, position_at(index, bytes, 5.0), true)
}

/// The position just before the end of a file.
fn at_its_end(_: &GcodeIndex, bytes: usize) -> u64 {
    u64::try_from(bytes).expect("a size") - 2
}

/// A slice labelling no extrusion type, so no object of it is ever laid.
const UNLABELLED: &[u8] = b";LAYER_CHANGE\n;Z:0.2\nG90\nM83\nG1 X10 Y10\nG1 X60 Y10 E2\nG1 X60 Y60 E2\n;LAYER_CHANGE\n;Z:0.4\nG1 X10 Y60 E2\n";

/// Every case of a check of a print shown the whole frame.
fn whole_frame_cases() -> Vec<WholeFrameCase> {
    let mut cases = plan_and_storage_cases();
    cases.extend(configuration_and_frame_cases());
    cases
}

/// Every case of a check of a print shown the whole frame for where it stands
/// in its plan, or for what the state directory will not hold.
fn plan_and_storage_cases() -> Vec<WholeFrameCase> {
    vec![
        WholeFrameCase {
            name: "before any object is laid",
            position: |_, _| 200,
            says: "names no extruded object laid at this point",
            ..WHOLE
        },
        WholeFrameCase {
            name: "a G-code laying an object on no layer",
            slice: "no layers",
            position: at_its_end,
            says: "names no layer at this point",
            ..WHOLE
        },
        WholeFrameCase {
            name: "a spool the layer's toolpath cannot be read from",
            aligned_over: Some(PETG_FIRST_LAYER(passed)),
            frame: || frame(PETG, FRAMES[0]),
            says: "the layer's planned toolpath could not be read from the print's spool",
            shown: ((1280, 720), false),
            before_check: Some(spool_unwritable),
            ..WHOLE
        },
        WholeFrameCase {
            name: "no camera snapshot address, an alert's frame",
            says: "no camera snapshot address is configured",
            by_alert: true,
            snapshot: false,
            ..WHOLE
        },
        WholeFrameCase {
            name: "a check image that cannot be written",
            aligned_over: Some(PETG_FIRST_LAYER(passed)),
            frame: marked_frame,
            says: "check image could not be made",
            shown: ((1920, 1080), false),
            shown_as: "the frame as the camera took it",
            before_check: Some(check_images_unwritable),
            ..WHOLE
        },
    ]
}

/// Every case of a check of a print shown the whole frame for what its
/// configuration, its alignment or its frame is.
fn configuration_and_frame_cases() -> Vec<WholeFrameCase> {
    vec![
        WholeFrameCase {
            name: "no calibration",
            slice: "jar-top-petg.gcode",
            calibration: None,
            aligned_over: None,
            position: laying_walls,
            frame: marked_frame,
            says: "no camera calibration is configured",
            shown: ((1280, 720), true),
            ..WHOLE
        },
        WholeFrameCase {
            name: "a G-code labelling no extrusion",
            slice: "",
            calibration: Some(as_committed),
            aligned_over: Some(Aligned {
                at: at_its_end,
                ..PETG_FIRST_LAYER(unavailable)
            }),
            position: at_its_end,
            frame: marked_frame,
            says: "lays no object to align",
            shown: ((1280, 720), true),
            ..WHOLE
        },
        WholeFrameCase {
            name: "alignment pending",
            slice: "jar-top-petg.gcode",
            calibration: Some(as_committed),
            aligned_over: None,
            position: before_first_layer_is_down,
            frame: marked_frame,
            says: "first-layer alignment is pending",
            shown: ((1280, 720), true),
            ..WHOLE
        },
        WholeFrameCase {
            name: "alignment inconclusive on a misplaced projection",
            slice: "jar-top-petg.gcode",
            calibration: Some(moved_calibration),
            aligned_over: Some(PETG_FIRST_LAYER(pending)),
            position: laying_walls,
            frame: || frame(PETG, FRAMES[0]),
            says: "first-layer alignment is inconclusive on the frame judged last",
            shown: ((1280, 720), false),
            ..WHOLE
        },
        WholeFrameCase {
            name: "alignment failed on the frame's resolution",
            slice: "fan-cut-test.gcode",
            calibration: Some(as_committed),
            aligned_over: Some(Aligned {
                case: "fan-cut-bridge",
                frame: "01-healthy-before-fault-p41.jpg",
                at: |index, bytes| position_at(index, bytes, 1.0),
                reaches: failed,
            }),
            position: |index, bytes| position_at(index, bytes, 1.0),
            frame: || frame("fan-cut-bridge", "01-healthy-before-fault-p41.jpg"),
            says: "the camera's frames are 1280x720 and the calibration's 1920x1080",
            shown: ((1280, 720), false),
            ..WHOLE
        },
        WholeFrameCase {
            name: "a camera moved past the drift tolerance",
            slice: "jar-top-petg.gcode",
            calibration: Some(as_committed),
            aligned_over: Some(PETG_FIRST_LAYER(passed)),
            position: laying_walls,
            frame: || shifted(&frame(PETG, FRAMES[0]), 20),
            says: "the camera has moved again since this print's first-layer correction was taken",
            shown: ((1280, 720), false),
            ..WHOLE
        },
        WholeFrameCase {
            name: "too few landmarks visible to verify drift",
            slice: "jar-top-petg.gcode",
            calibration: Some(as_committed),
            aligned_over: Some(PETG_FIRST_LAYER(passed)),
            position: laying_walls,
            frame: marked_frame,
            says: "fewer than two of the landmarks this print's first-layer correction was taken against are found",
            shown: ((1280, 720), true),
            ..WHOLE
        },
    ]
}

/// Every check of a print that cannot be shown a trustworthy three-panel
/// image is shown the whole frame, scaled whole to 1280x720 and never
/// cropped, its prompt's image line naming why; and a look at the printer,
/// which names no print — a start's bed check — answers the same, saying so.
#[tokio::test(flavor = "multi_thread")]
async fn every_other_check_is_shown_the_whole_frame_with_the_reason() {
    let calibration = committed();
    for installer in INSTALLERS {
        for case in whole_frame_cases() {
            let bytes = match case.slice {
                "" => UNLABELLED.to_vec(),
                "no layers" => NO_LAYERS.to_vec(),
                named => slice(named),
            };
            let spool = TempDir::new().expect("a spool directory");
            let index = index_of(&bytes, &spool.path().join("index.gcode"));
            let position = (case.position)(&index, bytes.len());
            let configured_calibration = case.calibration.map(|edit| edit(&calibration));
            let journey = Journey::new(installer, &bytes, position);
            let mut print_id = None;
            if let Some(over) = &case.aligned_over {
                let (aligned_print, verdict) = aligned(
                    &journey,
                    configured_calibration.as_ref().expect("a calibration"),
                    frame(over.case, over.frame),
                    (over.at)(&index, bytes.len()),
                )
                .await;
                assert!(
                    (over.reaches)(&verdict),
                    "{installer}, {}: the alignment was {verdict:?}",
                    case.name
                );
                print_id = Some(aligned_print);
                journey.at(position);
            }
            if let Some(prepare) = case.before_check {
                prepare(
                    &journey.root.path().join("state"),
                    print_id.expect("the print is known once its alignment is"),
                );
            }
            let camera = Camera {
                host: ScriptedHost::answering(vec![Scripted::frame((case.frame)())]).await,
                calibration: configured_calibration,
                snapshot: case.snapshot,
            };
            let interval = if case.by_alert { 3600 } else { 1 };
            let started = journey.start(&camera, interval, &json!([])).await;
            if case.by_alert {
                adopted(&started.server).await;
                alert(&started.server, &camera.host.url()).await;
            }
            let seen = journey.runs(1).await;
            let checked = read_handed(&seen[0]);
            let what = format!("{installer}, {}: {}", case.name, checked.note);
            assert!(checked.note.starts_with(case.shown_as), "{what}");
            assert!(checked.note.contains(case.says), "{what}");
            let (size, marked) = case.shown;
            if marked {
                is_the_whole_frame_scaled(&checked.image, &what);
            } else {
                let decoded = image::load_from_memory(&checked.image)
                    .expect("an image")
                    .to_rgb8();
                assert_eq!(decoded.dimensions(), size, "{what}");
            }
            started.server.stop().await;
        }
    }
}

/// A look at the printer names no print, so it answers the whole frame
/// scaled, saying there is no plan to draw — the bed check before a start.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_at_the_printer_answers_the_whole_frame_saying_no_print_is_named() {
    let bytes = slice("jar-top-petg.gcode");
    for installer in INSTALLERS {
        let journey = Journey::new(installer, &bytes, 0);
        journey.octoprint.reports("Operational", JobScript::idle());
        let camera = Camera {
            host: ScriptedHost::answering(vec![Scripted::frame(marked_frame_of((1920, 1080)))])
                .await,
            calibration: Some(committed()),
            snapshot: true,
        };
        let started = journey.start(&camera, 3600, &json!([])).await;
        let look: Value = presenting(OPERATOR)
            .get(format!("{}/look", started.server.base_url()))
            .send()
            .await
            .expect("the server answers")
            .json()
            .await
            .expect("JSON");
        let note = look["image_note"].as_str().unwrap_or_default();
        assert!(
            note.starts_with("the whole camera frame, scaled to fit 1280x720")
                && note.contains("no print is named")
                && note.ends_with(
                    "no sheet was found in it, so nothing in it is dimmed and no close-up of the sheet's edges is shown"
                ),
            "{installer}: {look}"
        );
        let shown = std::fs::read(look["image_path"].as_str().expect("a path"))
            .expect("the look's image is readable");
        is_the_whole_frame_scaled(&shown, installer);
        started.server.stop().await;
    }
}

/// A look at the printer of a recorded start-check frame, whose camera the
/// configured calibration does not fit, answers the whole frame over a
/// close-up of the sheet's edges and clips, located in the frame itself: the
/// bed check before a start sees the purge strand by the right clip enlarged,
/// and the frame dimmed beyond the sheet and its clips, the note saying only
/// what lies on them counts.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_at_the_printer_shows_the_sheets_edges_close_up_under_the_whole_frame() {
    looks_at_the_printer(
        "bed-clear-check",
        "clear-04-heating-before-first-layer-2044.jpg",
        true,
    )
    .await;
}

/// A look at the printer of a recorded frame of a sheet partly behind the
/// gantry — its lit band's edge along the gantry showing no step, or the
/// gantry's lit belt taken in with it — finds the sheet but not its whole
/// outline: panel 1 is the frame with
/// nothing dimmed, so the sheet the gantry leaves in view on its far side is
/// shown as brightly as the rest, and the note says sheet a part could sit on
/// is hidden, so the frame cannot show the bed clear.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_at_a_sheet_partly_behind_the_gantry_dims_nothing_and_says_so() {
    for file in [
        "partial-smooth-pei-20261031-164529.jpg",
        "partial-textured-20261031-162215.jpg",
        "partial-textured-20261008-140612.jpg",
    ] {
        looks_at_the_printer("bed-and-sheet-check", file, false).await;
    }
}

/// A look at the printer of a clear textured sheet blown to white by glare
/// beside the connector finds its whole outline, and its line says only what
/// lies on the sheet counts and nothing of sheet hidden: glare is lit sheet.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_at_a_clear_sheet_under_glare_calls_none_of_it_hidden() {
    looks_at_the_printer(
        "bed-and-sheet-check",
        "clear-textured-20261010-061436.jpg",
        true,
    )
    .await;
}

/// Take a look at the printer whose camera serves one recorded frame, through
/// each installer, and hold its image and its line to the frame: dimmed beyond
/// the sheet and its clips exactly when `dimmed`.
async fn looks_at_the_printer(case: &str, file: &str, dimmed: bool) {
    let bytes = slice("jar-top-petg.gcode");
    let shot = frame(case, file);
    let ending = if dimmed {
        "; panel 1 is dimmed beyond the sheet and its clips, because only what lies on the sheet or its clips counts"
    } else {
        "; the sheet's whole outline was not found in it, so sheet a part could sit on is hidden, and this frame cannot show the bed clear; nothing in panel 1 is dimmed"
    };
    let whole = image::load_from_memory(&shot)
        .expect("the frame decodes")
        .to_luma8();
    let height = whole.height() * 1280 / whole.width();
    let whole =
        image::imageops::resize(&whole, 1280, height, image::imageops::FilterType::Triangle);
    let located = sheet_edges(&SheetEdgesInputs {
        frame_jpeg: &shot,
        calibration: None,
    })
    .expect("the frame decodes")
    .expect("the sheet is located in the frame");
    assert_eq!(located.outline_whole, dimmed, "{file}");
    for installer in INSTALLERS {
        let journey = Journey::new(installer, &bytes, 0);
        journey.octoprint.reports("Operational", JobScript::idle());
        let camera = Camera {
            host: ScriptedHost::answering(vec![Scripted::frame(shot.clone())]).await,
            calibration: Some(committed()),
            snapshot: true,
        };
        let started = journey.start(&camera, 3600, &json!([])).await;
        let look: Value = presenting(OPERATOR)
            .get(format!("{}/look", started.server.base_url()))
            .send()
            .await
            .expect("the server answers")
            .json()
            .await
            .expect("JSON");
        assert_eq!(look["image_kind"], "whole_frame", "{installer}: {look}");
        assert_eq!(
            look["image_fallback"]["code"], "no_print",
            "{installer}: {look}"
        );
        let note = look["image_note"].as_str().unwrap_or_default();
        assert!(
            note.starts_with("the whole camera frame, scaled to fit 1280x720")
                && note.contains("as panel 1; panel 2 under it is a close-up of the sheet's edges and clips at twice that scale")
                && note.ends_with(ending),
            "{installer}: {look}"
        );
        let shown = image::load_from_memory(
            &std::fs::read(look["image_path"].as_str().expect("a path"))
                .expect("the look's image is readable"),
        )
        .expect("the look's image decodes")
        .to_luma8();
        assert_eq!(shown.width(), 1280, "{installer}");
        assert!(
            shown.height() > 32 + height + 32,
            "{installer}: no close-up"
        );
        let (mut kept, mut beyond) = ((0.0, 0.0), (0.0, 0.0));
        for y in (0..height).step_by(9) {
            for x in (0..1280).step_by(9) {
                let frame = f64::from(whole.get_pixel(x, y).0[0]);
                let panel = f64::from(shown.get_pixel(x, y + 32).0[0]);
                let point = [
                    (f64::from(x) + 0.5) / located.whole_scale,
                    (f64::from(y) + 0.5) / located.whole_scale,
                ];
                if dimmed && located.outside_the_clips(point) {
                    beyond = (beyond.0 + (panel - frame * DIMMED).abs(), beyond.1 + 1.0);
                } else {
                    kept = (kept.0 + (panel - frame).abs(), kept.1 + 1.0);
                }
            }
        }
        assert!(
            kept.1 > 0.0 && kept.0 / kept.1 < 4.0,
            "{installer}: panel 1 is not the frame where nothing is dimmed"
        );
        assert!(
            !dimmed || (beyond.1 > 0.0 && beyond.0 / beyond.1 < 4.0),
            "{installer}: panel 1 is not dimmed beyond the sheet and its clips"
        );
        started.server.stop().await;
    }
}

/// Where the whitened strand by the right clip lies on the frame its case
/// derives from clear-04, along the middle of the polygon its case records the
/// whitening inside.
const PALE_STRAND: [[f64; 2]; 3] = [[1086.0, 196.0], [1072.0, 226.0], [1058.0, 256.0]];

/// The bed picture a start request's turn is handed — a look at the printer,
/// naming no print — shows each of the sheet's corners as the frame shows it
/// in panel 3, at least three times its size in the camera frame, and its line
/// says so. On the frame whose purge strand by the right clip was whitened,
/// the strand lies inside the corner view by that clip, and the picture's
/// pixels there are the frame's own; the recorded clear bed is shown the same
/// views.
#[tokio::test(flavor = "multi_thread")]
async fn the_bed_picture_shows_each_corner_of_the_sheet_enlarged_with_the_pale_strand_in_view() {
    let pale = "recolour-clear-04-white-purge-strand-2044.jpg";
    let clear = "clear-02-bed-raised-1921.jpg";
    let (pale_located, pale_shown, pale_source) = bed_picture(pale).await;
    let (clear_located, clear_shown, _) = bed_picture(clear).await;
    for (file, located, shown) in [
        (pale, &pale_located, &pale_shown),
        (clear, &clear_located, &clear_shown),
    ] {
        assert!(!located.corners.is_empty(), "{file}");
        assert!(
            located.corner_scale >= 3.0,
            "{file}: panel 3 at {}",
            located.corner_scale
        );
        assert_eq!(
            shown.dimensions(),
            (located.width, located.height),
            "{file}: the served picture is not the bed picture"
        );
    }
    let names = |located: &printobserver_panels::SheetEdges| {
        located
            .corners
            .iter()
            .map(|view| (view.name, view.rect))
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&pale_located), names(&clear_located));
    let views: Vec<_> = PALE_STRAND
        .iter()
        .map(|point| {
            let holding: Vec<_> = pale_located
                .corners
                .iter()
                .filter(|view| {
                    let [_, _, w, h] = view.rect;
                    let at = [0, 1]
                        .map(|axis| (point[axis] - view.origin[axis]) * pale_located.corner_scale);
                    at[0] >= 0.0 && at[1] >= 0.0 && at[0] < f64::from(w) && at[1] < f64::from(h)
                })
                .collect();
            assert_eq!(holding.len(), 1, "{point:?} is in {} views", holding.len());
            let view = holding[0];
            assert!(
                view.corner[0] > 1000.0 && view.corner[1] < 260.0,
                "{point:?} is in the view of the corner at {:?}, not the one by the right clip",
                view.corner
            );
            // The picture shows the frame there: the strand's own pale grey.
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a point inside the view, checked just above"
            )]
            let at = [0, 1].map(|axis| {
                view.rect[axis]
                    + ((point[axis] - view.origin[axis]) * pale_located.corner_scale) as u32
            });
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a recorded point inside the frame"
            )]
            let frame = f64::from(pale_source.get_pixel(point[0] as u32, point[1] as u32).0[0]);
            let picture = f64::from(pale_shown.get_pixel(at[0], at[1]).0[0]);
            assert!(
                (picture - frame).abs() < 24.0,
                "{point:?}: the picture shows {picture} where the frame shows {frame}"
            );
            view.name
        })
        .collect();
    assert!(views.windows(2).all(|pair| pair[0] == pair[1]), "{views:?}");
}

/// Take a look at the printer whose camera serves one recorded start-check
/// frame, and answer the bed picture as the panels crate locates it, the
/// picture the server served, and the frame; its line is held to saying what
/// panel 3 is.
async fn bed_picture(
    file: &str,
) -> (
    printobserver_panels::SheetEdges,
    image::GrayImage,
    image::GrayImage,
) {
    let bytes = slice("jar-top-petg.gcode");
    let shot = frame("bed-clear-check", file);
    let located = sheet_edges(&SheetEdgesInputs {
        frame_jpeg: &shot,
        calibration: None,
    })
    .expect("the frame decodes")
    .expect("the sheet is located in the frame");
    let journey = Journey::new(INSTALLERS[0], &bytes, 0);
    journey.octoprint.reports("Operational", JobScript::idle());
    let camera = Camera {
        host: ScriptedHost::answering(vec![Scripted::frame(shot.clone())]).await,
        calibration: Some(committed()),
        snapshot: true,
    };
    let started = journey.start(&camera, 3600, &json!([])).await;
    let look: Value = presenting(OPERATOR)
        .get(format!("{}/look", started.server.base_url()))
        .send()
        .await
        .expect("the server answers")
        .json()
        .await
        .expect("JSON");
    let note = look["image_note"].as_str().unwrap_or_default();
    assert!(
        note.contains(
            "; panel 3 under that is each of the sheet's corners the frame shows, where its clips stand, as the frame shows it at four times panel 1's scale or more, cut from the full frame"
        ),
        "{file}: {look}"
    );
    let shown = image::load_from_memory(
        &std::fs::read(look["image_path"].as_str().expect("a path"))
            .expect("the look's image is readable"),
    )
    .expect("the look's image decodes")
    .to_luma8();
    started.server.stop().await;
    let source = image::load_from_memory(&shot)
        .expect("the frame decodes")
        .to_luma8();
    (located, shown, source)
}

/// Wait until a condition holds.
async fn until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !condition() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what} never happened"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A previous-check record that cannot be read back, or that names a frame
/// gone from the store or one that no longer decodes, leaves panel 3 empty rather than the check without an
/// image; and the record goes once the print closes, and is swept at the next
/// start when one is left behind.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_previous_frame_empties_panel_3_and_the_record_goes_with_the_print() {
    let bytes = slice("jar-top-petg.gcode");
    let calibration = committed();
    let frames = FRAMES.map(|file| frame(PETG, file));
    let installer = INSTALLERS[0];
    let spool = TempDir::new().expect("a spool directory");
    let index = index_of(&bytes, &spool.path().join("index.gcode"));
    let past_first = position_at(&index, bytes.len(), 0.6);
    let walls = position_laying(
        &index,
        bytes.len(),
        position_at(&index, bytes.len(), 5.0),
        true,
    );
    let journey = Journey::new(installer, &bytes, past_first);
    let (print_id, verdict) =
        aligned(&journey, &calibration, frame(PETG, FIRST_LAYER), past_first).await;
    assert!(
        matches!(verdict, PrintAlignment::Passed { .. }),
        "{verdict:?}"
    );
    journey.at(walls);
    let record = journey
        .root
        .path()
        .join("state")
        .join("previous-check")
        .join(format!("{print_id}.json"));
    std::fs::write(&record, b"not a record").expect("a record is corrupted");

    let camera = Camera {
        host: ScriptedHost::answering(vec![
            Scripted::frame(frames[0].clone()),
            Scripted::frame(frames[1].clone()),
            // The store keeps a frame by its bytes, so the third is another.
            Scripted::frame(frames[2].clone()),
        ])
        .await,
        calibration: Some(calibration.clone()),
        snapshot: true,
    };
    let url = camera.host.url();
    // Each alert's check is composed of the camera's own frame, the next of
    // the script, whatever the detector's picture is.
    let detector =
        ScriptedHost::answering(vec![Scripted::frame(marked_frame_of(DETECTOR_PICTURE))]).await;
    let calibrated = calibration_at(&calibration, &url);
    let started = journey.start(&camera, 3600, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id);
    alert(&started.server, &detector.url()).await;
    let first = read_handed(&journey.runs(1).await[0]);
    let (on, fix) = (&calibrated, correction_of(&verdict));
    let expected = |now: &[u8]| expected_composite(&index, walls, now, None, &url, on, fix);
    assert_eq!(
        first.image,
        expected(&frames[0]),
        "a record that cannot be read back leaves panel 3 empty"
    );
    assert!(first.note.contains("panel 3 empty"), "{}", first.note);

    // The record now names the first alert's stored frame; take that away.
    let named: Value =
        printobserver_types::serde_json::from_slice(&std::fs::read(&record).expect("a record"))
            .expect("the record is JSON");
    std::fs::remove_file(named["frame"].as_str().expect("a frame path"))
        .expect("the stored frame is removable");
    alert(&started.server, &detector.url()).await;
    let second = read_handed(&journey.runs(2).await[1]);
    assert_eq!(
        second.image,
        expected(&frames[1]),
        "a previous frame gone from the store leaves panel 3 empty"
    );
    assert!(second.note.contains("panel 3 empty"), "{}", second.note);

    // The record now names the second alert's frame; make it no image.
    let named: Value =
        printobserver_types::serde_json::from_slice(&std::fs::read(&record).expect("a record"))
            .expect("the record is JSON");
    std::fs::write(
        named["frame"].as_str().expect("a frame path"),
        b"these bytes are no image",
    )
    .expect("the stored frame is writable");
    alert(&started.server, &detector.url()).await;
    let third = read_handed(&journey.runs(3).await[2]);
    assert_eq!(
        third.image,
        expected(&frames[2]),
        "a previous frame that no longer decodes leaves panel 3 empty"
    );

    journey.octoprint.reports("Operational", JobScript::idle());
    until("the closed print's record is swept", || !record.exists()).await;
    started.server.stop().await;

    std::fs::write(&record, b"{}").expect("a record is left behind");
    let restarted = journey.start(&camera, 3600, &json!([])).await;
    until("a closed print's record is swept at start", || {
        !record.exists()
    })
    .await;
    restarted.server.stop().await;
}

/// The measured finding's section of one run's prompt — what follows its
/// heading up to the event — or nothing when the run was handed none.
pub(crate) fn measured_section(seen: &Value) -> Option<String> {
    let (prompt, _) = handed(seen);
    let (before, after) = [MEASURED_HEADING, UNCONFIRMED_HEADING]
        .into_iter()
        .find_map(|heading| prompt.split_once(heading))?;
    let (section, _) = after
        .split_once("## The event")
        .unwrap_or_else(|| panic!("the finding is not ahead of the event:\n{prompt}"));
    assert!(
        !before.contains("## The event") && !before.contains("## The situation"),
        "the finding is not the prompt's first section:\n{prompt}"
    );
    Some(section.trim().to_owned())
}

/// Assert that the second check's turn was handed `found` first, apart from
/// its image's line, and that each answer it gave carrying on past it was
/// refused naming it until the server escalated it to a person, which the
/// print's history holds as that turn's answer: the turn's runs are the
/// journey's second to fourth.
pub(crate) async fn handed_first_then_refused_until_escalated(
    journey: &Journey,
    server: &Running,
    print_id: PrintId,
    found: &MeasuredFinding,
) {
    let runs = journey.runs(1 + FINDING_REFUSALS).await;
    let second = read_handed(&runs[1]);
    assert_eq!(
        measured_section(&runs[1]).as_deref(),
        Some(format!("{}: {}.", found.kind.name(), found.says).as_str()),
        "the check is handed the finding first, naming the frame it was measured against"
    );
    assert!(
        found
            .says
            .contains("nothing the image seems to show overrules it"),
        "{}",
        found.says
    );
    assert!(
        !second.note.contains(&found.says) && !second.note.contains("measured by the server"),
        "the image's line carries the finding as well: {}",
        second.note
    );
    for run in &runs[2..=FINDING_REFUSALS] {
        assert_eq!(
            stdin_text(run),
            finding_refusal(found, "continue"),
            "an answer carrying on past the finding is refused naming it"
        );
    }
    let deadline = tokio::time::Instant::now() + PATIENCE;
    let answered = loop {
        let answered = history_of(server, print_id, "agent_assessment").await;
        if answered.len() >= 2 {
            break answered;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the second turn's answer was never written down"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let escalation = &answered[1]["payload"]["assessment"];
    assert_eq!(escalation["escalating"], true, "{escalation}");
    let why = escalation["why"].as_str().unwrap_or_default();
    assert!(
        why.starts_with(SERVER_ESCALATED) && why.contains(&found.says),
        "the person is told of the finding by the server: {why}"
    );
    assert_eq!(
        answered[0]["payload"]["assessment"]["escalating"], false,
        "the first check, with no finding, was taken as answered"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        journey.seen().len(),
        1 + FINDING_REFUSALS,
        "the turn went on after its third refusal"
    );
    let requested = history_of(server, print_id, "action_requested").await;
    assert!(
        !requested.iter().any(|event| {
            matches!(
                event["payload"]["action"]["action"].as_str(),
                Some("pause" | "cancel")
            )
        }),
        "a pause or cancel was asked for though nobody asked for one: {requested:?}"
    );
}

/// The text one run's harness was handed: a run handed an image is handed a
/// stream-json frame carrying it, and one handed none its text alone.
pub(crate) fn stdin_text(seen: &Value) -> String {
    let stdin = seen["stdin"]
        .as_str()
        .expect("the harness was handed input");
    let framed = stdin
        .lines()
        .next()
        .and_then(|line| printobserver_types::serde_json::from_str::<Value>(line).ok())
        .and_then(|frame| {
            frame["message"]["content"]
                .as_array()?
                .iter()
                .find_map(|block| block["text"].as_str().map(str::to_owned))
        });
    framed.unwrap_or_else(|| stdin.trim_end().to_owned())
}

/// One kind of event in a print's history, oldest first.
async fn history_of(server: &Running, print_id: PrintId, kind: &str) -> Vec<Value> {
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
    let mut found: Vec<Value> = body["events"]
        .as_array()
        .expect("a history answers its events")
        .iter()
        .filter(|event| event["kind"] == json!(kind))
        .cloned()
        .collect();
    found.reverse();
    found
}

/// A check whose frame shows the parts this layer lays where an earlier
/// check's frame at least 3 mm lower in the plan had them, carried down with
/// the bed, is handed that measured finding first, apart from its image's
/// line, naming that check's frame, and its every answer carrying on is
/// refused until the server escalates it to a person; the check that frame was
/// taken at, with no frame that far below it, is told nothing of a finding;
/// and the frames and heights checks are measured from go with the print.
#[tokio::test(flavor = "multi_thread")]
async fn measured_finding_a_check_over_parts_that_stopped_growing_is_handed_it_first() {
    let bytes = slice("air-print-plate-three-layers.gcode");
    let calibration = committed_1280x720();
    let installer = INSTALLERS[0];
    let spool = TempDir::new().expect("a spool directory");
    let index = index_of(&bytes, &spool.path().join("index.gcode"));
    let growing = position_at(&index, bytes.len(), 0.8);
    let stopped = position_at(&index, bytes.len(), 5.8);
    let journey = Journey::new(installer, &bytes, growing);
    let (print_id, verdict) = aligned(
        &journey,
        &calibration,
        frame(AIR_PRINT, AIR_GROWING),
        growing,
    )
    .await;
    assert!(
        matches!(verdict, PrintAlignment::Passed { .. }),
        "the air print's first layers pass: {verdict:?}"
    );
    let camera = Camera {
        host: ScriptedHost::answering(vec![
            Scripted::frame(frame(AIR_PRINT, AIR_GROWING)),
            Scripted::frame(frame(AIR_PRINT, AIR_STOPPED)),
        ])
        .await,
        calibration: Some(calibration.clone()),
        snapshot: true,
    };
    // Each alert's check is composed of the camera's own frame, the next of
    // the script, whatever the detector's picture is.
    let detector =
        ScriptedHost::answering(vec![Scripted::frame(marked_frame_of(DETECTOR_PICTURE))]).await;
    let started = journey.start(&camera, 3600, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id);

    alert(&started.server, &detector.url()).await;
    let runs = journey.runs(1).await;
    let first = read_handed(&runs[0]);
    assert!(
        first.note.starts_with("the three-panel check image")
            && !first.note.contains("measured")
            && measured_section(&runs[0]).is_none(),
        "the first check, with no frame 3 mm below it, is told nothing of growth: {}",
        first.note
    );
    let first_at = first
        .frame_captured_at
        .expect("the alert's situation says when its frame was captured");

    journey.at(stopped);
    alert(&started.server, &detector.url()).await;
    handed_first_then_refused_until_escalated(
        &journey,
        &started.server,
        print_id,
        &not_grown_finding(first_at, 5.0),
    )
    .await;

    let record = journey
        .root
        .path()
        .join("state")
        .join("checked-frames")
        .join(format!("{print_id}.json"));
    assert!(record.exists(), "the print's checked frames are kept");
    journey.octoprint.reports("Operational", JobScript::idle());
    until("the closed print's checked frames are swept", || {
        !record.exists()
    })
    .await;
    started.server.stop().await;
}

/// The jar top that came loose at about Z 10 mm and was pushed right under
/// the head.
pub(crate) const DETACHED: &str = "jar-top-wrong-material-detach-spaghetti";

/// A check whose frame shows this layer's walls over bare sheet where the
/// previous check's frame had the jar top is handed first, apart from its
/// image's line, the measured finding that the part is off its walls, its
/// place empty, once a second frame shows it too, naming that check's frame,
/// and its every answer carrying on
/// is refused until the server escalates it to a person; the check before it,
/// over the part in its place, is told nothing of a finding.
#[tokio::test(flavor = "multi_thread")]
async fn measured_finding_a_check_over_a_part_pushed_off_its_walls_is_handed_it_first() {
    let bytes = slice("jar-top-brim.gcode");
    let calibration = committed();
    let installer = INSTALLERS[0];
    let spool = TempDir::new().expect("a spool directory");
    let index = index_of(&bytes, &spool.path().join("index.gcode"));
    // The positions the print recorded for each frame
    // (`crates/printobserver-panels/tests/fixtures/frames.json`), in the
    // slice it printed byte for byte.
    let (in_place, moved) = (1_609_341, 1_889_117);
    let journey = Journey::new(installer, &bytes, position_at(&index, bytes.len(), 1.8));
    let (print_id, verdict) = aligned(
        &journey,
        &calibration,
        frame(DETACHED, "agent-006-obs-191658-p04.3.jpg"),
        position_at(&index, bytes.len(), 1.8),
    )
    .await;
    assert!(
        matches!(verdict, PrintAlignment::Passed { .. }),
        "the jar top's first layers pass: {verdict:?}"
    );
    let camera = Camera {
        host: ScriptedHost::answering(vec![
            Scripted::frame(frame(DETACHED, "agent-020-obs-193110-p34.3.jpg")),
            Scripted::frame(frame(DETACHED, "agent-026-obs-193913-p40.2.jpg")),
        ])
        .await,
        calibration: Some(calibration.clone()),
        snapshot: true,
    };
    let detector =
        ScriptedHost::answering(vec![Scripted::frame(marked_frame_of(DETECTOR_PICTURE))]).await;
    journey.at(in_place);
    let started = journey.start(&camera, 3600, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id);

    alert(&started.server, &detector.url()).await;
    let runs = journey.runs(1).await;
    let first = read_handed(&runs[0]);
    assert!(
        first.note.starts_with("the three-panel check image")
            && !first.note.contains("its place is empty")
            && measured_section(&runs[0]).is_none(),
        "the check over the part in its place is told nothing of its place: {}",
        first.note
    );
    let first_at = first
        .frame_captured_at
        .expect("the alert's situation says when its frame was captured");

    journey.at(moved);
    let checked = journey.checked_frames(print_id);
    alert(&started.server, &detector.url()).await;
    journey.measures_after(print_id, checked.as_deref()).await;
    journey.sends_on(moved, &camera.host, 3).await;
    handed_first_then_refused_until_escalated(
        &journey,
        &started.server,
        print_id,
        &moved_finding(first_at),
    )
    .await;
    started.server.stop().await;
}

/// Measuring resumes once the printer's own stop ends: an alert at the stop
/// is handed no finding, and once the job has moved on from where it stopped,
/// the next check, whose frame shows the jar top pushed off its walls, is
/// handed that finding first and its answer carrying on is refused naming it.
#[tokio::test(flavor = "multi_thread")]
async fn measured_finding_resumes_once_the_printers_own_stop_has_ended() {
    let bytes = slice("jar-top-brim.gcode");
    let calibration = committed();
    let installer = INSTALLERS[0];
    let spool = TempDir::new().expect("a spool directory");
    let index = index_of(&bytes, &spool.path().join("index.gcode"));
    // The positions the print recorded for each frame
    // (`crates/printobserver-panels/tests/fixtures/frames.json`); the stop
    // stands more than a host's sent lines before the moved frame's.
    let (in_place, moved) = (1_609_341, 1_889_117);
    let stopped = moved - 2 * printobserver_core::PLANNED_CHANGE_REACH_BYTES;
    let journey = Journey::new(installer, &bytes, position_at(&index, bytes.len(), 1.8));
    let (print_id, verdict) = aligned(
        &journey,
        &calibration,
        frame(DETACHED, "agent-006-obs-191658-p04.3.jpg"),
        position_at(&index, bytes.len(), 1.8),
    )
    .await;
    assert!(
        matches!(verdict, PrintAlignment::Passed { .. }),
        "the jar top's first layers pass: {verdict:?}"
    );
    let camera = Camera {
        host: ScriptedHost::answering(vec![
            Scripted::frame(frame(DETACHED, "agent-020-obs-193110-p34.3.jpg")),
            Scripted::frame(frame(DETACHED, "agent-020-obs-193110-p34.3.jpg")),
            Scripted::frame(frame(DETACHED, "agent-026-obs-193913-p40.2.jpg")),
        ])
        .await,
        calibration: Some(calibration.clone()),
        snapshot: true,
    };
    let detector =
        ScriptedHost::answering(vec![Scripted::frame(marked_frame_of(DETECTOR_PICTURE))]).await;
    journey.at(in_place);
    let started = journey.start(&camera, 3600, &json!([])).await;
    assert_eq!(adopted(&started.server).await, print_id);

    alert(&started.server, &detector.url()).await;
    let runs = journey.runs(1).await;
    assert_eq!(measured_section(&runs[0]), None, "the part in its place");

    // The extruder stalls; OctoPrint goes on saying `Printing`.
    journey.at(stopped);
    journey
        .octoprint
        .pushes_logs(&[STALL, BUSY_PAUSED_FOR_USER, PARKED]);
    let reached = || history_of(&started.server, print_id, "printer_stop_reached");
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while reached().await.is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the stop is recorded"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    alert(&started.server, &detector.url()).await;
    let runs = journey.runs(2).await;
    assert_eq!(measured_section(&runs[1]), None, "an alert at the stop");

    // A person continues at the printer, and the job moves on past the stop.
    journey.at(moved);
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while history_of(&started.server, print_id, "printer_stop_ended")
        .await
        .is_empty()
    {
        assert!(tokio::time::Instant::now() < deadline, "the stop ends");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // The stop's frame, its bed parked below the plan's height, is no frame a
    // later check is measured against: the check before the stop is.
    let before = read_handed(&runs[0])
        .frame_captured_at
        .expect("the check before the stop says when its frame was captured");
    let checked = journey.checked_frames(print_id);
    alert(&started.server, &detector.url()).await;
    journey.measures_after(print_id, checked.as_deref()).await;
    journey.sends_on(moved, &camera.host, 4).await;
    let runs = journey.runs(2 + FINDING_REFUSALS).await;
    let found = moved_finding(before);
    assert_eq!(
        measured_section(&runs[2]).as_deref(),
        Some(format!("{}: {}.", found.kind.name(), found.says).as_str()),
        "the check after the stop is handed the moved finding first"
    );
    for run in &runs[3..] {
        assert_eq!(
            stdin_text(run),
            finding_refusal(&found, "continue"),
            "an answer carrying on past it is refused naming it"
        );
    }
    started.server.stop().await;
}

/// Run `printobserver-server-compose` with these arguments.
fn compose(arguments: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_printobserver-server-compose"))
        .args(arguments)
        .output()
        .expect("the composer runs")
}

/// What the composer's journeys hand it: a configuration with and without a
/// calibration or a camera address, a slice, a frame that composes and one
/// that cannot, and where the image goes.
struct Composing {
    journey: Journey,
    _host: ScriptedHost,
    _spool: TempDir,
    url: String,
    bare: PathBuf,
    config: PathBuf,
    no_stream: PathBuf,
    gcode: PathBuf,
    good_frame: PathBuf,
    blind_frame: PathBuf,
    out: PathBuf,
    index: GcodeIndex,
    position: String,
}

impl Composing {
    /// Lay the composer's inputs out under a journey's own root.
    fn new() -> Self {
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let bytes = slice("jar-top-petg.gcode");
        let journey = Journey::new(INSTALLERS[0], &bytes, 0);
        let host = runtime.block_on(ScriptedHost::answering(vec![Scripted::frame(Vec::new())]));
        let url = host.url();
        let root = journey.root.path().to_path_buf();
        copy_tree(
            committed_skill().parent().expect("the skill's directory"),
            &root.join("state").join("skills").join("printobserver"),
        );
        let bare = configured(INSTALLERS[0], &journey.root, &journey.octoprint, &url, 3600);
        let mut calibrated = committed();
        calibrated["camera_snapshot_url"] = Value::String(url.clone());
        let calibration_file = root.join("calibration.json");
        std::fs::write(
            &calibration_file,
            printobserver_types::serde_json::to_vec(&calibrated).expect("JSON"),
        )
        .expect("written");
        let with_calibration = |snapshot: bool| {
            let mut document: toml::Value =
                toml::from_str(&std::fs::read_to_string(&bare).expect("the configuration"))
                    .expect("a document");
            let camera = document["camera"].as_table_mut().expect("a camera table");
            camera.insert(
                "calibration".to_owned(),
                toml::Value::String(calibration_file.display().to_string()),
            );
            if !snapshot {
                camera.remove("snapshot_url");
            }
            let path = root.join(format!("calibrated-{snapshot}.toml"));
            std::fs::write(&path, toml::to_string(&document).expect("it renders"))
                .expect("written");
            path
        };
        let config = with_calibration(true);
        let no_stream = with_calibration(false);
        let gcode = root.join("print.gcode");
        std::fs::write(&gcode, &bytes).expect("the slice");
        let good_frame = root.join("frame.jpg");
        std::fs::write(&good_frame, frame(PETG, FRAMES[0])).expect("a frame");
        let blind_frame = root.join("blind.jpg");
        std::fs::write(&blind_frame, marked_frame()).expect("a frame");
        let spool = TempDir::new().expect("a spool directory");
        let index = index_of(&bytes, &spool.path().join("index.gcode"));
        let position = laying_walls(&index, bytes.len()).to_string();
        Self {
            journey,
            _host: host,
            _spool: spool,
            url,
            bare,
            config,
            no_stream,
            gcode,
            good_frame,
            blind_frame,
            out: root.join("check-image.jpg"),
            index,
            position,
        }
    }

    /// Run the composer over these inputs, at the walls' position.
    fn run(&self, config: &Path, gcode: &Path, frame: &Path, out: &Path) -> std::process::Output {
        let text = |path: &Path| path.to_str().expect("a path").to_owned();
        compose(&[
            "--config",
            &text(config),
            "--gcode",
            &text(gcode),
            "--frame",
            &text(frame),
            "--position",
            &self.position,
            "--out",
            &text(out),
        ])
    }
}

/// The composer writes the check image a print's first check at a file
/// position is shown, and says its size and the image line.
#[test]
fn the_composer_writes_the_image_a_first_check_is_shown() {
    let inputs = Composing::new();
    let done = inputs.run(
        &inputs.config,
        &inputs.gcode,
        &inputs.good_frame,
        &inputs.out,
    );
    assert_eq!(
        done.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
    let said: Value = printobserver_types::serde_json::from_slice(&done.stdout).expect("JSON");
    let written = std::fs::read(&inputs.out).expect("the image is written");
    assert_eq!(said["width"], 1024);
    assert_eq!(said["height"], IMAGE_HEIGHT);
    assert_eq!(said["bytes"], written.len());
    assert!(
        said["note"]
            .as_str()
            .is_some_and(|note| note.starts_with(printobserver_server::COMPOSITE_NOTE)),
        "{said}"
    );
    assert_eq!(
        written,
        expected_composite(
            &inputs.index,
            inputs.position.parse().expect("a position"),
            &frame(PETG, FRAMES[0]),
            None,
            &inputs.url,
            &calibration_at(&committed(), &inputs.url),
            None,
        ),
        "the composer's image is the one a print's first check at that position is shown"
    );
}

/// Arguments the composer cannot read exit 2, and a configuration, file or
/// frame it cannot use exits 1, each naming why and printing nothing.
#[test]
fn the_composer_refuses_what_it_cannot_compose_naming_why() {
    for (arguments, said) in [
        (vec![], "--config is required"),
        (vec!["--colour", "red"], "is no option"),
        (vec!["--out", "a", "--out", "b"], "is given twice"),
        (vec!["--out", ""], "takes a value"),
        (
            vec![
                "--config",
                "c",
                "--gcode",
                "g",
                "--frame",
                "f",
                "--position",
                "x",
                "--out",
                "o",
            ],
            "is no count of bytes",
        ),
    ] {
        let done = compose(&arguments);
        assert_eq!(done.status.code(), Some(2), "{arguments:?}");
        assert!(done.stdout.is_empty(), "{arguments:?} printed an answer");
        let stderr = String::from_utf8_lossy(&done.stderr);
        assert!(stderr.contains(said), "{arguments:?}: {stderr}");
    }
    let inputs = Composing::new();
    let root = inputs.journey.root.path();
    let missing = root.join("absent");
    let elsewhere = root.join("no-such-directory").join("image.jpg");
    let (config, gcode, good, out) = (
        &inputs.config,
        &inputs.gcode,
        &inputs.good_frame,
        &inputs.out,
    );
    for ((config, gcode, frame, out), said) in [
        ((&missing, gcode, good, out), "absent"),
        (
            (&inputs.bare, gcode, good, out),
            "names no camera.calibration",
        ),
        (
            (&inputs.no_stream, gcode, good, out),
            "names no camera.snapshot_url",
        ),
        ((config, &missing, good, out), "is unreadable"),
        ((config, gcode, &missing, out), "is unreadable"),
        (
            (config, gcode, &inputs.blind_frame, out),
            "no check image: fewer than two",
        ),
        ((config, gcode, good, &elsewhere), "cannot be written"),
    ] {
        let done = inputs.run(config, gcode, frame, out);
        assert_eq!(done.status.code(), Some(1), "{said}");
        assert!(done.stdout.is_empty(), "{said}: it printed an answer");
        let stderr = String::from_utf8_lossy(&done.stderr);
        assert!(stderr.contains(said), "{said}: {stderr}");
    }
}

/// The probe refuses an image it could not attach — none there, or a file
/// that is no image — before it reads any configuration or runs a turn.
#[test]
fn the_probe_refuses_an_image_it_cannot_attach() {
    let root = TempDir::new().expect("a journey's own root");
    let not_an_image = root.path().join("notes.txt");
    std::fs::write(&not_an_image, b"no picture here").expect("written");
    let signature_only = root.path().join("signature.jpg");
    std::fs::write(&signature_only, [0xff, 0xd8, 0xff, 0xe0]).expect("written");
    let absent = root.path().join("absent.jpg");
    for (image, said) in [
        (&absent, "absent.jpg is unreadable"),
        (&not_an_image, "no JPEG image"),
        (&signature_only, "no JPEG image"),
    ] {
        let done = std::process::Command::new(env!("CARGO_BIN_EXE_printobserver-server-probe"))
            .args([
                "--config",
                "missing.toml",
                "--session",
                "s",
                "--prompt",
                "p",
                "--image",
                image.to_str().expect("a path"),
            ])
            .output()
            .expect("the probe runs");
        assert_eq!(done.status.code(), Some(1), "{image:?}");
        assert!(done.stdout.is_empty(), "it printed an answer");
        let stderr = String::from_utf8_lossy(&done.stderr);
        assert!(
            stderr.contains(said) && !stderr.contains("missing.toml"),
            "{stderr}"
        );
    }
}

/// The probe's inputs, and `OneHarness`'s published mock harness on the
/// search path under the name the configured harness is found by.
struct Probing {
    inputs: Composing,
    search: std::ffi::OsString,
    usage: PathBuf,
    answer: Value,
    invocations: PathBuf,
}

impl Probing {
    fn new() -> Self {
        let inputs = Composing::new();
        let root = inputs.journey.root.path().to_path_buf();
        let programs = root.join("programs");
        std::fs::create_dir_all(&programs).expect("the harness's directory");
        std::fs::copy(
            env!("CARGO_BIN_EXE_printobserver-server-mock-harness"),
            programs.join(format!("claude{}", std::env::consts::EXE_SUFFIX)),
        )
        .expect("the harness is in place");
        let search = std::env::join_paths(std::iter::once(programs).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )))
        .expect("a search path");
        let usage = root.join("usage.txt");
        std::fs::write(&usage, "printobserver context [--json]\n").expect("the usage");
        Self {
            inputs,
            search,
            usage,
            answer: answering("continue", "the walls are going down clean"),
            invocations: root.join("invocations.jsonl"),
        }
    }

    /// The probe run over the configuration with `arguments`.
    fn run(&self, arguments: &[&std::ffi::OsStr]) -> std::process::Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_printobserver-server-probe"))
            .arg("--config")
            .arg(&self.inputs.config)
            .args(arguments)
            .env("PATH", &self.search)
            .env("MOCK_STDOUT", crate::lean_checks::streamed(&self.answer))
            .env("MOCK_INVOCATION_LOG", &self.invocations)
            .output()
            .expect("the probe runs")
    }

    /// What every harness process was handed, in order.
    fn received(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.invocations)
            .unwrap_or_default()
            .lines()
            .map(|line| printobserver_types::serde_json::from_str(line).expect("a record"))
            .collect()
    }

    /// One prompt probed, `extra` beside it: the run's result is printed, and
    /// what the harness process was handed is answered.
    fn probe(&self, extra: &[&std::ffi::OsStr]) -> Value {
        let mut arguments: Vec<&std::ffi::OsStr> = ["--session", "base", "--prompt"]
            .map(AsRef::as_ref)
            .to_vec();
        arguments.push("what does a call cost".as_ref());
        arguments.extend_from_slice(extra);
        let done = self.run(&arguments);
        let stderr = String::from_utf8_lossy(&done.stderr);
        assert_eq!(done.status.code(), Some(0), "{stderr}");
        let printed: Value = printobserver_types::serde_json::from_slice(&done.stdout)
            .unwrap_or_else(|error| panic!("the probe printed no result ({error}): {stderr}"));
        assert_eq!(
            printed["structured"], self.answer,
            "the probe printed another run's result: {printed}"
        );
        // The per-call usage the real-print suite reads its figures from.
        assert_eq!(
            printed["calls"][0]["cache_write_tokens"], 4_000,
            "the probe printed no per-call usage: {printed}"
        );
        self.received().last().expect("the harness ran").clone()
    }
}

/// The replacing system text a harness process was handed.
fn system_of(run: &Value) -> String {
    let arguments: Vec<&str> = run["argv"]
        .as_array()
        .expect("the arguments")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let Some(file) = arguments
        .windows(2)
        .find(|pair| pair[0] == "--system-prompt-file")
        .map(|pair| pair[1])
    else {
        panic!("no replacing system prompt: {arguments:?}");
    };
    run["files"][file]
        .as_str()
        .unwrap_or_else(|| panic!("the system prompt file was not recorded: {run}"))
        .to_owned()
}

/// The probe, handed a configuration it loads and a harness found by name as
/// the server finds one, runs its prompt in a session of its own and prints
/// that run's result and its per-call usage. With an image, the harness is
/// handed that prompt alone — none of what a check adds to one — and that one
/// image, under the skill and the tool framing as its replacing system text;
/// with `--no-system`, the same prompt with that system text empty. Asked to
/// compact a print whose conversation recorded no turn, it refuses, naming why.
#[test]
fn the_probe_prints_the_result_of_the_run_it_asked_for() {
    let probing = Probing::new();
    let frame = &probing.inputs.good_frame;
    let with_image = probing.probe(&[
        "--usage".as_ref(),
        probing.usage.as_os_str(),
        "--image".as_ref(),
        frame.as_os_str(),
    ]);
    let (prompt, image) = handed(&with_image);
    // Less everything a check adds: no event, no usage, no instructions.
    assert_eq!(prompt, "what does a call cost");
    assert_eq!(
        image,
        std::fs::read(frame).expect("the frame reads"),
        "the harness was handed another image"
    );
    let system = system_of(&with_image);
    assert!(
        system.ends_with(printobserver_oneharness::TOOL_FRAMING)
            && system.starts_with("# Supervising a print"),
        "the system text is not the skill and the tool framing:\n{system}"
    );

    let harness_alone = probing.probe(&["--no-system".as_ref()]);
    assert_eq!(
        system_of(&harness_alone),
        "",
        "--no-system sent system text"
    );

    // A print whose conversation recorded no turn has nothing to compact: the
    // probe says so, prints nothing and starts no harness process.
    let ran = probing.received().len();
    let print = PrintId::new().to_string();
    let compacted = probing.run(&["--compact-print".as_ref(), print.as_ref()]);
    let stderr = String::from_utf8_lossy(&compacted.stderr);
    assert_eq!(compacted.status.code(), Some(1), "{stderr}");
    assert!(compacted.stdout.is_empty(), "it printed a compaction");
    assert!(
        stderr.contains(&format!(
            "print {print} records no turn with calls to compact after"
        )),
        "{stderr}"
    );
    assert_eq!(
        probing.received().len(),
        ran,
        "a compaction of nothing ran the harness"
    );
}
