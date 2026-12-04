//! Panel 1 drawn over the calibration plate its calibration was fitted on:
//! the plate's own slice (`gcode/calibration-plate-250x220.gcode`, the local
//! slice of `tests/real-prints/cameras/core-one-2026-11-27-plate`, one 0.2 mm
//! layer), read through the real index builder, drawn whole through
//! `core-one-2026-11-27.json` on that capture's stored 1920x1080 frame at bed
//! Z 1.22 (`frames/calibration-plate/frame-z01.22-1920x1080.jpg`), and held
//! to the hand marks `core-one-2026-11-27.marks.json` places on that frame's
//! plate edges.
//!
//! The frame was taken with the finished plate 1.02 mm below the nozzle's
//! plane panel 1 draws on, which moves its drawing by about a pixel there.

use image::RgbImage;
use image::imageops::FilterType;
use printobserver_panels::compose::{PANEL_HEIGHT, PANEL_WIDTH, compose_check_image};
use printobserver_panels::{CameraCalibration, CheckImageInputs};
use printobserver_types::Timestamp;
use printobserver_types::serde_json::{self, Value};

use crate::panel_one::{decode, first_panel};
use crate::support::{decoded, frame, index, root, snapshot_url};

/// The fixtures' case the frame and slice are filed under.
const CASE: &str = "calibration-plate";

/// The stored frame, at bed Z 1.22.
const FRAME: &str = "frame-z01.22-1920x1080.jpg";

/// The bed's Z the printer read back as the frame was taken.
const FRAME_Z_MM: f64 = 1.22;

/// The source frame's width, in pixels.
const SOURCE_WIDTH: f64 = 1920.0;

/// The source frame's height, in pixels.
const SOURCE_HEIGHT: f64 = 1080.0;

/// The calibration fitted on the plate's frames.
fn calibration() -> CameraCalibration {
    CameraCalibration::from_json(
        &std::fs::read(root().join("tests/real-prints/cameras/core-one-2026-11-27.json"))
            .expect("the committed calibration"),
    )
    .expect("the committed calibration is valid")
}

/// The calibration's stated error: its fit's RMS reprojection, in source
/// pixels.
fn stated_error_px() -> f64 {
    let calibration: Value = serde_json::from_slice(
        &std::fs::read(root().join("tests/real-prints/cameras/core-one-2026-11-27.json"))
            .expect("the committed calibration"),
    )
    .expect("JSON");
    calibration["fit"]["rms_reprojection_px"]
        .as_f64()
        .expect("the fit states its error")
}

/// Every hand mark on the Z 1.22 frame's plate edges, in source pixels.
fn marked() -> Vec<[f64; 2]> {
    let marks: Value = serde_json::from_slice(
        &std::fs::read(root().join("tests/real-prints/cameras/core-one-2026-11-27.marks.json"))
            .expect("the committed marks"),
    )
    .expect("JSON");
    let first = &marks["frames"][0];
    assert_eq!(first["file"], "frame-z01.22.jpg", "the marks' first frame");
    first["curves"]
        .as_array()
        .expect("curves")
        .iter()
        .flat_map(|curve| curve["px"].as_array().expect("points").clone())
        .map(|point| [point[0].as_f64().expect("x"), point[1].as_f64().expect("y")])
        .collect()
}

/// Where panel 1 draws the plate's walls, every one sent, in source pixels:
/// the pixels the drawing turned wall red that the plain frame was not.
fn drawn_walls() -> Vec<[f64; 2]> {
    let calibration = calibration();
    let index = index(CASE);
    let (layer, _) = index.first_object_layer().expect("the plate's layer");
    let path = index.layer_toolpath(layer).expect("the layer");
    let end = path
        .segments
        .iter()
        .map(|segment| segment.ends_at)
        .max()
        .expect("the layer lays something");
    let current = frame(CASE, FRAME);
    let url = snapshot_url();
    let image = compose_check_image(&CheckImageInputs {
        current_jpeg: &current,
        current_at: Timestamp::now(),
        camera_snapshot_url: &url,
        previous: None,
        outlines: index.object_outlines(),
        active_object: 0,
        toolpath: &path,
        object_layer_below: None,
        print_z_mm: FRAME_Z_MM,
        calibration: &calibration,
        correction: None,
        file_position_bytes: Some(end),
        facts: None,
        head_trail_mm: &[],
        reported_head_mm: None,
    })
    .expect("the plate's frame composes against its own calibration");
    let first: RgbImage = first_panel(&decode(&image));
    let plain = image::imageops::resize(
        &decoded(CASE, FRAME),
        PANEL_WIDTH,
        PANEL_HEIGHT,
        FilterType::Triangle,
    );
    let scale = SOURCE_WIDTH / f64::from(PANEL_WIDTH);
    first
        .enumerate_pixels()
        .filter(|(x, y, pixel)| {
            let [r, g, b] = pixel.0;
            let was = plain.get_pixel(*x, *y).0[0];
            r >= 170 && g <= 110 && b <= 110 && r.abs_diff(was) > 60
        })
        .map(|(x, y, _)| [(f64::from(x) + 0.5) * scale, (f64::from(y) + 0.5) * scale])
        .collect()
}

/// The RMS, over every mark, of its distance to the nearest drawn wall pixel
/// once `moved` has moved the drawing, in source pixels.
fn rms_from_marks(
    marks: &[[f64; 2]],
    drawn: &[[f64; 2]],
    moved: impl Fn([f64; 2]) -> [f64; 2],
) -> f64 {
    let moved: Vec<[f64; 2]> = drawn.iter().map(|point| moved(*point)).collect();
    let squares: f64 = marks
        .iter()
        .map(|mark| {
            moved
                .iter()
                .map(|point| (point[0] - mark[0]).powi(2) + (point[1] - mark[1]).powi(2))
                .fold(f64::INFINITY, f64::min)
        })
        .sum();
    let count = u32::try_from(marks.len()).expect("a count");
    (squares / f64::from(count)).sqrt()
}

/// The plate's walls are drawn on its hand-marked edges within the
/// calibration's stated error; the same drawing turned 180 degrees, or moved
/// twice that error along either axis, is not.
#[test]
fn panel_one_draws_the_plate_on_its_marked_edges_within_the_calibrations_error() {
    let error = stated_error_px();
    let marks = marked();
    let drawn = drawn_walls();
    assert!(
        marks.len() >= 100 && drawn.len() >= 1_000,
        "{} marks, {} drawn wall pixels",
        marks.len(),
        drawn.len()
    );
    let here = rms_from_marks(&marks, &drawn, |point| point);
    assert!(
        here <= error,
        "the walls are {here:.2} px RMS from the marks, past the stated {error:.2}"
    );
    let flipped = rms_from_marks(&marks, &drawn, |[x, y]| {
        [SOURCE_WIDTH - x, SOURCE_HEIGHT - y]
    });
    assert!(
        flipped > error,
        "turned 180 degrees, the walls are {flipped:.2} px RMS from the marks"
    );
    let shift = 2.0 * error;
    for (axis, moved) in [
        ("x", rms_from_marks(&marks, &drawn, |[x, y]| [x + shift, y])),
        ("y", rms_from_marks(&marks, &drawn, |[x, y]| [x, y + shift])),
    ] {
        assert!(
            moved > error,
            "moved {shift:.1} px along {axis}, the walls are {moved:.2} px RMS from the marks"
        );
    }
}
