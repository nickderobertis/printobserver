//! A recorded print's own frames, each shown to its check as the server shows
//! a check of that print.
//!
//! The print is the PETG funnel of `tests/real-prints/petg-funnel-stalls-and-hairs`:
//! its extruder stalled twice, the firmware parked the head and lowered the bed
//! each time, a person resumed it, and hairs grew over its sloped top. What
//! each frame is — its layer, its height, and whether the head was parked — and
//! the calibration it is drawn through are read from the case's own
//! `case.json`, and where each was taken from the frames' manifest in
//! `printobserver-panels`' fixtures, which holds every position to the frame's
//! recorded progress through the file. The frames are plain copies there, and
//! the slice the core's plain copy of the file it printed, so every file
//! position is the print's own. The server is the real composition over the
//! scripted `OctoPrint` and a scripted camera, as the composite-check journeys
//! run it.
//!
//! The recording kept no frame of the first layer, and the operator's recheck
//! of the camera on its first kept frame, far above that layer, leaves the
//! alignment pending: so the journey writes the passed verdict the case records
//! in its place, as the real-print replay does. Each check is then held open
//! while the journey moves the job to the next frame's recorded position, so
//! every check reads exactly the frame and position the case records. A frame
//! of the head parked at the printer's own stop shows the bed lowered off the
//! plan's height, so it is checked while the printer reports the print paused,
//! and shown the whole frame for it.

use core::time::Duration;
use std::path::PathBuf;

use printobserver_core::TOLD_FALLBACK;
use printobserver_octoprint::standin::JobScript;
use printobserver_server::{PrintAlignment, Running};
use printobserver_types::PrintId;
use printobserver_types::serde_json::{Value, json};

use crate::camera_checked::{history, payloads};
use crate::camera_host::{Scripted, ScriptedHost};
use crate::composite_checks::{
    Camera, FILE, Journey, adopted, alert, aligned, block_under, frame, measured_section, sha256,
    slice,
};
use crate::lean_checks::handed;
use crate::printer_stop_fixture::{BUSY_PAUSED_FOR_USER, RECORDED_STALL};

/// The installer whose template the journeys run.
const INSTALLER: &str = "scripts/install.sh";

/// The recorded print the frames are of.
pub(crate) const CASE: &str = "petg-funnel-stalls-and-hairs";

/// The plain copy of the file it printed.
pub(crate) const SLICE: &str = "petg-funnel.gcode";

/// The seconds between two checks: long enough that a check released is
/// held again before the next one starts.
const INTERVAL_S: i64 = 2;

/// How the label of a frame the case derives, rather than the camera took,
/// begins.
const DERIVED: &str = "derived, not a camera frame:";

/// The most a G-code line of the slice holds, which a recorded position may
/// stand from its progress through the file.
const LONGEST_LINE: f64 = 256.0;

/// One kept frame: its file, the position it was taken at, the layer and
/// height the case records there, and whether the head was parked at the
/// printer's own stop, its bed lowered off that height.
pub(crate) struct Kept {
    pub(crate) file: String,
    pub(crate) position: u64,
    pub(crate) layer: u64,
    pub(crate) z_mm: f64,
    pub(crate) parked: bool,
}

/// The repository's root.
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// One committed JSON document, from the repository's root.
fn document(relative: &str) -> Value {
    printobserver_types::serde_json::from_slice(
        &std::fs::read(root().join(relative)).unwrap_or_else(|error| panic!("{relative}: {error}")),
    )
    .unwrap_or_else(|error| panic!("{relative}: {error}"))
}

/// The case's own record.
fn case() -> Value {
    document(&format!("tests/real-prints/{CASE}/case.json"))
}

/// Every frame the case keeps from the camera, in the order they were taken:
/// what the case records of each, and the position the frames' manifest
/// records it at, held to the frame's recorded progress through a file of
/// `size` bytes. A frame the case derives from one of them, which no camera
/// took, is not among them.
pub(crate) fn kept(size: usize) -> Vec<Kept> {
    let manifest = document("crates/printobserver-panels/tests/fixtures/frames.json");
    let size = f64::from(u32::try_from(size).expect("a slice under 4 GB"));
    case()["frames"]
        .as_array()
        .expect("the case's frames")
        .iter()
        .filter(|recorded| {
            !recorded["label"]
                .as_str()
                .is_some_and(|label| label.starts_with(DERIVED))
        })
        .map(|recorded| {
            let file = recorded["file"].as_str().expect("a file").to_owned();
            let entry = manifest["frames"]
                .as_array()
                .expect("the manifest's frames")
                .iter()
                .find(|entry| entry["case"] == CASE && entry["file"] == file.as_str())
                .unwrap_or_else(|| panic!("the manifest copies {file}"));
            let position = entry["file_position_bytes"].as_u64().expect("a position");
            let progress = recorded["progress_pct"].as_f64().expect("a progress");
            let at = f64::from(u32::try_from(position).expect("a position under 4 GB"));
            assert!(
                (progress / 100.0 * size - at).abs() <= LONGEST_LINE,
                "{file}: position {position} is not its progress {progress}% through the file"
            );
            Kept {
                position,
                layer: recorded["layer"].as_u64().expect("a layer"),
                z_mm: recorded["z_mm"].as_f64().expect("a height"),
                parked: recorded.get("not_at_print_height").is_some(),
                file,
            }
        })
        .collect()
}

/// The calibration the case names, relative to its own directory.
pub(crate) fn calibration() -> Value {
    let named = case()["camera_calibration"]
        .as_str()
        .expect("the case names a calibration")
        .to_owned();
    document(&format!("tests/real-prints/{CASE}/{named}"))
}

/// The job at `position`, printing, or paused there.
pub(crate) fn job_at(journey: &Journey, size: usize, position: u64, paused: bool) {
    let mut job = JobScript::printing(
        FILE,
        i64::try_from(size).expect("a size"),
        i64::try_from(position).expect("a position"),
        600,
    );
    if paused {
        "Paused".clone_into(&mut job.state);
        journey.octoprint.reports("Paused", job);
    } else {
        journey.octoprint.reports("Printing", job);
    }
}

/// The situation a check's prompt carried.
fn situation(seen: &Value) -> Value {
    let (prompt, _) = handed(seen);
    block_under(&prompt, "## The situation when this turn began")
}

/// Serve the print's checks, the camera answering every kept frame in turn.
async fn serving(journey: &Journey, kept: &[Kept]) -> (Running, ScriptedHost) {
    let host = ScriptedHost::answering(
        kept.iter()
            .map(|kept| Scripted::frame(frame(CASE, &kept.file)))
            .collect(),
    )
    .await;
    let camera = Camera {
        host,
        calibration: Some(calibration()),
        snapshot: true,
    };
    let started = journey.start(&camera, INTERVAL_S, &json!([])).await;
    (started.server, camera.host)
}

/// What the case records of its alignment in place of a first-layer frame,
/// read from its `case.json`: the offset of the passed verdict the replay writes.
fn recorded_alignment_offset() -> f64 {
    case()["no_first_layer_frame"]["offset_px"]
        .as_f64()
        .expect("the case records its alignment")
}

/// Hold one check's situation to what its kept frame is shown: the
/// three-panel image at the frame's recorded layer and height, or, for the
/// head parked off the plan's height, the whole frame because the print is
/// paused, told at the first such check and named no more after it.
fn held_to_its_record(kept: &Kept, layers: usize, shown: &Value, told_paused: &mut bool) {
    let note = shown["image"].as_str().unwrap_or_default();
    if kept.parked {
        assert_eq!(
            shown["image_kind"], "whole_frame",
            "{}: {shown:#}",
            kept.file
        );
        if *told_paused {
            assert_eq!(
                shown.get("image_fallback"),
                None,
                "{}: {shown:#}",
                kept.file
            );
            assert!(
                note.contains(&format!("because {TOLD_FALLBACK}")),
                "{}: {shown:#}",
                kept.file
            );
        } else {
            assert_eq!(
                shown["image_fallback"]["code"], "paused",
                "{}: {shown:#}",
                kept.file
            );
            *told_paused = true;
        }
    } else {
        assert_eq!(
            shown["image_kind"], "three_panel",
            "{}: {shown:#}",
            kept.file
        );
        assert!(
            note.contains(&format!(
                "panel 1: layer {}/{layers}, Z {:.2} mm",
                kept.layer, kept.z_mm
            )),
            "{} is drawn at layer {} (Z {}): {note}",
            kept.file,
            kept.layer,
            kept.z_mm
        );
    }
}

/// Write the passed verdict the case records where the server keeps a print's
/// alignment, as the real-print replay writes it, once the calibration's limit
/// is shown to hold it.
pub(crate) fn write_the_recorded_alignment(journey: &Journey, print_id: PrintId) {
    let offset_px = recorded_alignment_offset();
    let limit = calibration()["alignment_max_offset_px"]
        .as_f64()
        .expect("a limit");
    assert!(
        offset_px <= limit,
        "{offset_px} px is past the calibration's {limit}"
    );
    let verdicts = journey.root.path().join("state").join("alignment");
    std::fs::create_dir_all(&verdicts).expect("the verdicts' directory");
    std::fs::write(
        verdicts.join(format!("{print_id}.json")),
        json!({ "verdict": "passed", "offset_px": offset_px }).to_string(),
    )
    .expect("the recorded verdict is written");
}

/// Each kept frame of the funnel is shown to its check as the three-panel
/// check image drawn from the print's own G-code at the layer the case records
/// it at, its camera judged unmoved since the calibration on each; but for the
/// two of the head parked at the printer's own stops, each checked while the
/// printer reports the print paused and shown the whole frame for it, as a
/// check of a paused print is.
///
/// The case keeps no frame of its first layer, and the server's own judgement
/// of its first kept frame, far above that layer, finds nothing it can trust:
/// so the case records its alignment, and the journey writes that passed
/// verdict where the server keeps it, as the real-print replay does, before
/// the print's checks run.
#[tokio::test(flavor = "multi_thread")]
async fn each_kept_frame_of_the_funnel_is_drawn_at_its_recorded_layer() {
    let bytes = slice(SLICE);
    let kept = kept(bytes.len());
    let layers = bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| *line == b";LAYER_CHANGE")
        .count();
    let first = &kept[0];
    let journey = Journey::new(INSTALLER, &bytes, first.position);
    let (print_id, verdict) = aligned(
        &journey,
        &calibration(),
        frame(CASE, &first.file),
        first.position,
    )
    .await;
    assert_eq!(
        verdict,
        PrintAlignment::Pending,
        "a frame at layer {} is no frame to find the first layer on",
        first.layer
    );
    write_the_recorded_alignment(&journey, print_id);

    let hold = journey.root.path().join("hold");
    std::fs::write(&hold, b"").expect("the hold is writable");
    job_at(&journey, bytes.len(), first.position, false);
    let (server, _camera) = serving(&journey, &kept).await;
    assert_eq!(adopted(&server).await, print_id);
    assert!(
        matches!(
            server.print_alignment(print_id),
            PrintAlignment::Passed { .. }
        ),
        "the recorded verdict stands: {:?}",
        server.print_alignment(print_id)
    );
    let mut told_paused = false;
    for (count, one) in kept.iter().enumerate() {
        job_at(&journey, bytes.len(), one.position, one.parked);
        if count > 0 {
            std::fs::remove_file(&hold).expect("the hold is removable");
            tokio::time::sleep(Duration::from_millis(400)).await;
            std::fs::write(&hold, b"").expect("the hold is writable");
        }
        let seen = journey.runs(count + 1).await;
        let shown = situation(&seen[count]);
        held_to_its_record(one, layers, &shown, &mut told_paused);
    }
    let _ = std::fs::remove_file(&hold);

    // The camera is judged unmoved on every frame drawn on, the recheck's
    // included, and never on a frame of the head parked off the plan's height.
    let views = payloads(&history(&server, print_id).await, "camera_view_judged");
    let judged: std::collections::BTreeSet<String> = views
        .iter()
        .map(|view| view["frame_sha256"].as_str().unwrap_or_default().to_owned())
        .collect();
    let drawn: std::collections::BTreeSet<String> = kept
        .iter()
        .filter(|one| !one.parked)
        .map(|one| sha256(&frame(CASE, &one.file)))
        .collect();
    assert_eq!(judged, drawn, "{views:#?}");
    for view in &views {
        assert_eq!(view["outcome"], "unshifted", "{view:#}");
    }
    server.stop().await;
}

/// An alert at the printer's own stop is handed no measured finding, though
/// `OctoPrint` goes on saying the print is printing: the firmware has parked
/// the head and lowered the bed 50 mm off the plan's height, as the recorded
/// position reports say, so the frame shows the funnel's walls on bare sheet
/// where the frame before had it where nothing moved, and the stop holds the
/// print without a pause from anybody. Its check is told the bed's height
/// beside the plan's, the camera in place, and is shown the whole frame for
/// the lowered bed rather than the plan drawn at a height the bed is not at.
/// The check before the stop, over the sound funnel, is told nothing of a
/// finding either.
#[tokio::test(flavor = "multi_thread")]
async fn an_alert_at_the_printers_own_stop_is_handed_no_measured_finding() {
    let bytes = slice(SLICE);
    let kept = kept(bytes.len());
    let (sound, parked) = (&kept[0], &kept[1]);
    assert!(
        !sound.parked && parked.parked,
        "{} is sound and {} parked",
        sound.file,
        parked.file
    );
    let journey = Journey::new(INSTALLER, &bytes, sound.position);
    let (print_id, _) = aligned(
        &journey,
        &calibration(),
        frame(CASE, &sound.file),
        sound.position,
    )
    .await;
    write_the_recorded_alignment(&journey, print_id);
    job_at(&journey, bytes.len(), sound.position, false);
    let camera = Camera {
        host: ScriptedHost::answering(vec![
            Scripted::frame(frame(CASE, &sound.file)),
            Scripted::frame(frame(CASE, &parked.file)),
        ])
        .await,
        calibration: Some(calibration()),
        snapshot: true,
    };
    // Each alert's check is composed of the camera's own frame, the next of
    // the script, whatever the detector's picture is.
    let detector = ScriptedHost::answering(vec![Scripted::frame(frame(CASE, &sound.file))]).await;
    let started = journey.start(&camera, 3600, &json!([])).await;
    let server = started.server;
    assert_eq!(adopted(&server).await, print_id);

    alert(&server, &detector.url()).await;
    let runs = journey.runs(1).await;
    assert_eq!(
        measured_section(&runs[0]),
        None,
        "the check over the sound funnel is told nothing of a finding"
    );

    // The extruder stalls: the firmware parks the head and lowers the bed at
    // its own screen, the job still reading `Printing`.
    job_at(&journey, bytes.len(), parked.position, false);
    journey.octoprint.pushes_logs(&RECORDED_STALL);
    journey.octoprint.pushes_logs(&[BUSY_PAUSED_FOR_USER]);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while payloads(&history(&server, print_id).await, "printer_stop_reached").is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the printer's own stop is recorded"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    alert(&server, &detector.url()).await;
    let runs = journey.runs(2).await;
    let shown = situation(&runs[1]);
    assert_eq!(shown["image_kind"], "whole_frame", "{shown:#}");
    assert_eq!(shown["image_fallback"]["code"], "bed_lowered", "{shown:#}");
    assert_eq!(shown["printer_state"], "printing", "{shown:#}");
    let (prompt, _) = handed(&runs[1]);
    let facts = block_under(&prompt, "## The print's facts");
    assert_eq!(
        facts["bed"],
        json!({ "z_mm": 69.0, "lowered_mm": 50.0 }),
        "{facts:#}"
    );
    assert_eq!(facts["slicer"]["z_mm"], json!(parked.z_mm), "{facts:#}");
    assert_eq!(facts["camera_view"], "in_place", "{facts:#}");
    assert_eq!(
        measured_section(&runs[1]),
        None,
        "the check at the printer's own stop is handed no measured finding: {shown:#}"
    );
    assert_eq!(shown.get("measured_finding"), None, "{shown:#}");
    server.stop().await;
}
