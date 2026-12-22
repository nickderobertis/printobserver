//! A recorded print's own frames, each shown to its check as the server shows
//! a check of that print.
//!
//! The print is the PETG funnel of `tests/real-prints/petg-funnel-stalls-and-hairs`:
//! its extruder stalled twice, the firmware parked the head and lowered the bed
//! each time, a person resumed it, and hairs grew over its sloped top. Its
//! frames are plain copies in `printobserver-panels`' fixtures and its slice the
//! core's plain copy of the file it printed, so every file position is the
//! print's own. The server is the real composition over the scripted
//! `OctoPrint` and a scripted camera, as the composite-check journeys run it,
//! configured with `core-one-2026-11-29.json`, the calibration the case names.
//!
//! The recording kept no frame of the first layer, so the alignment is decided
//! as the operator's recheck of the camera decides it, on the case's first
//! frame at its own position; each check is then held open while the journey
//! moves the job to the next frame's recorded position, so every check reads
//! exactly the frame and position the case records. A frame of the head parked
//! at the printer's own stop shows the bed lowered off the plan's height, so it
//! is checked while the printer reports the print paused, and shown the whole
//! frame for it.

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
    Camera, FILE, Journey, adopted, aligned, block_under, frame, sha256, slice,
};
use crate::lean_checks::handed;

/// The installer whose template the journeys run.
const INSTALLER: &str = "scripts/install.sh";

/// The recorded print the frames are of.
const CASE: &str = "petg-funnel-stalls-and-hairs";

/// The plain copy of the file it printed.
const SLICE: &str = "petg-funnel.gcode";

/// The seconds between two checks: long enough that a check released is
/// held again before the next one starts.
const INTERVAL_S: i64 = 2;

/// One kept frame: its file, the position the case records it at, the layer
/// and height the plan has there, and whether the head was parked at the
/// printer's own stop, its bed lowered off that height.
struct Kept {
    file: &'static str,
    position: u64,
    layer: usize,
    z_mm: f64,
    parked: bool,
}

/// Every frame the case keeps, in the order they were taken, at the position
/// `tests/real-prints/petg-funnel-stalls-and-hairs/case.json` records each.
const KEPT: [Kept; 8] = [
    Kept {
        file: "01-sound.jpg",
        position: 3_655_190,
        layer: 137,
        z_mm: 18.98,
        parked: false,
    },
    Kept {
        file: "02-head-parked.jpg",
        position: 3_691_111,
        layer: 138,
        z_mm: 19.0,
        parked: true,
    },
    Kept {
        file: "03-resumed-after-stall.jpg",
        position: 3_742_013,
        layer: 140,
        z_mm: 19.38,
        parked: false,
    },
    Kept {
        file: "04-first-hairs.jpg",
        position: 4_340_337,
        layer: 164,
        z_mm: 22.58,
        parked: false,
    },
    Kept {
        file: "05-hairs-head-parked.jpg",
        position: 4_563_097,
        layer: 172,
        z_mm: 23.6,
        parked: true,
    },
    Kept {
        file: "06-hairs-steady.jpg",
        position: 4_766_017,
        layer: 180,
        z_mm: 24.6,
        parked: false,
    },
    Kept {
        file: "07-hairs-denser.jpg",
        position: 5_555_317,
        layer: 206,
        z_mm: 28.4,
        parked: false,
    },
    Kept {
        file: "08-hairs-heavy.jpg",
        position: 5_655_248,
        layer: 209,
        z_mm: 29.0,
        parked: false,
    },
];

/// The layers the print's plan lays.
const LAYERS: usize = 212;

/// The calibration the case names.
fn calibration() -> Value {
    printobserver_types::serde_json::from_slice(
        &std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/real-prints/cameras/core-one-2026-11-29.json"),
        )
        .expect("the committed calibration"),
    )
    .expect("JSON")
}

/// The job at `position`, printing, or paused there.
fn job_at(journey: &Journey, size: usize, position: u64, paused: bool) {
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
async fn serving(journey: &Journey) -> (Running, ScriptedHost) {
    let host = ScriptedHost::answering(
        KEPT.iter()
            .map(|kept| Scripted::frame(frame(CASE, kept.file)))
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
    let case: Value = printobserver_types::serde_json::from_slice(
        &std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/real-prints")
                .join(CASE)
                .join("case.json"),
        )
        .expect("the case's record"),
    )
    .expect("JSON");
    case["no_first_layer_frame"]["offset_px"]
        .as_f64()
        .expect("the case records its alignment")
}

/// Hold one check's situation to what its kept frame is shown: the
/// three-panel image at the frame's recorded layer and height, or, for the
/// head parked off the plan's height, the whole frame because the print is
/// paused, told at the first such check and named no more after it.
fn held_to_its_record(kept: &Kept, shown: &Value, told_paused: &mut bool) {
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
                "panel 1: layer {}/{LAYERS}, Z {:.2} mm",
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
fn write_the_recorded_alignment(journey: &Journey, print_id: PrintId) {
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
    let journey = Journey::new(INSTALLER, &bytes, KEPT[0].position);
    let (print_id, verdict) = aligned(
        &journey,
        &calibration(),
        frame(CASE, KEPT[0].file),
        KEPT[0].position,
    )
    .await;
    assert_eq!(
        verdict,
        PrintAlignment::Pending,
        "a frame at layer {} is no frame to find the first layer on",
        KEPT[0].layer
    );
    write_the_recorded_alignment(&journey, print_id);

    let hold = journey.root.path().join("hold");
    std::fs::write(&hold, b"").expect("the hold is writable");
    job_at(&journey, bytes.len(), KEPT[0].position, false);
    let (server, _camera) = serving(&journey).await;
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
    for (count, kept) in KEPT.iter().enumerate() {
        job_at(&journey, bytes.len(), kept.position, kept.parked);
        if count > 0 {
            std::fs::remove_file(&hold).expect("the hold is removable");
            tokio::time::sleep(Duration::from_millis(400)).await;
            std::fs::write(&hold, b"").expect("the hold is writable");
        }
        let seen = journey.runs(count + 1).await;
        let shown = situation(&seen[count]);
        held_to_its_record(kept, &shown, &mut told_paused);
    }
    let _ = std::fs::remove_file(&hold);

    // The camera is judged unmoved on every frame drawn on, the recheck's
    // included, and never on a frame of the head parked off the plan's height.
    let views = payloads(&history(&server, print_id).await, "camera_view_judged");
    let judged: std::collections::BTreeSet<String> = views
        .iter()
        .map(|view| view["frame_sha256"].as_str().unwrap_or_default().to_owned())
        .collect();
    let drawn: std::collections::BTreeSet<String> = KEPT
        .iter()
        .filter(|kept| !kept.parked)
        .map(|kept| sha256(&frame(CASE, kept.file)))
        .collect();
    assert_eq!(judged, drawn, "{views:#?}");
    for view in &views {
        assert_eq!(view["outcome"], "unshifted", "{view:#}");
    }
    server.stop().await;
}
