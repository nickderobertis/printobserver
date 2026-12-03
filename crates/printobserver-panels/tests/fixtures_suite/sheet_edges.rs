//! A look at the printer's image over recorded frames of the bed before a
//! print: the committed 1280x720 start-check frames, whose camera no committed
//! calibration fits, located in the frame itself; and the 2026-11-28
//! 1920x1080 empty-sheet frames, located through the calibration fitted the
//! day before and, without it, in the frame.
//!
//! What a start's bed check relies on is held on the image as decoded: the
//! whole frame above, the sheet's edges below at twice its scale, each strip
//! showing the edge with the sheet below and its surroundings above, and the
//! purge strand by the right clip on the two frames that carry one.

use image::RgbImage;
use printobserver_panels::{
    CameraCalibration, LocatedBy, SheetEdges, SheetEdgesInputs, sheet_edges,
};

use crate::support::{decoded, frame, root};

/// The committed start-check frames.
const START_CHECK_FRAMES: [&str; 8] = [
    "clear-01-bed-lowered-1727.jpg",
    "clear-02-bed-raised-1921.jpg",
    "clear-03-bed-raised-2044.jpg",
    "clear-04-heating-before-first-layer-2044.jpg",
    "clear-05-head-parked-2219.jpg",
    "not-clear-01-one-stray-strand-2218.jpg",
    "not-clear-02-failed-print-left-on-bed-1546.jpg",
    "not-clear-03-parts-and-strands-0415.jpg",
];

/// Where the purge strand by the right clip lies on the two frames that carry
/// it, read off the frames by hand: its darkest pixels run from (1084, 198) to
/// (1062, 234).
const STRAND: [[f64; 2]; 3] = [[1084.0, 199.0], [1075.0, 214.0], [1064.0, 232.0]];

/// The supervising model's no-resize bound: the long edge, and the image's
/// tokens counted in 28-pixel squares.
const MAX_LONG_EDGE: u32 = 2576;
const MAX_IMAGE_TOKENS: u32 = 4784;

/// The calibration the empty-sheet frames were taken under.
fn calibration() -> CameraCalibration {
    CameraCalibration::from_json(
        &std::fs::read(root().join("tests/real-prints/cameras/core-one-2026-11-27.json"))
            .expect("the committed calibration is there"),
    )
    .expect("the committed calibration is valid")
}

/// One frame's image, which must be made.
fn made(case: &str, file: &str, calibration: Option<&CameraCalibration>) -> SheetEdges {
    sheet_edges(&SheetEdgesInputs {
        frame_jpeg: &frame(case, file),
        calibration: calibration.map(|it| (it, it.camera_snapshot_url.as_str())),
    })
    .expect("a recorded frame decodes")
    .unwrap_or_else(|| panic!("{case}/{file}: no sheet located"))
}

/// The image as a model receives it: its JPEG, decoded.
fn image_of(edges: &SheetEdges) -> RgbImage {
    image::load_from_memory(&edges.jpeg)
        .expect("the image decodes")
        .to_rgb8()
}

/// A pixel's grey.
fn grey(image: &RgbImage, at: [u32; 2]) -> f64 {
    let [red, green, blue] = image.get_pixel(at[0], at[1]).0;
    (299.0 * f64::from(red) + 587.0 * f64::from(green) + 114.0 * f64::from(blue)) / 1000.0
}

/// What every image must be: panel 1 the whole frame at the scale a whole
/// frame is shown at, the close-up at least twice that, and the
/// image within the size the model takes it at unscaled.
fn holds_the_shape(what: &str, edges: &SheetEdges, frame_width: u32) {
    let image = image_of(edges);
    assert_eq!(image.dimensions(), (edges.width, edges.height), "{what}");
    assert_eq!(
        edges.width, 1280,
        "{what}: panel 1 is the whole frame's width"
    );
    let whole = 1280.0 / f64::from(frame_width);
    assert!((edges.whole_scale - whole).abs() < 1e-9, "{what}");
    assert!(
        edges.close_up_scale / edges.whole_scale >= 2.0 - 1e-9,
        "{what}: the close-up is {} the whole frame's scale",
        edges.close_up_scale / edges.whole_scale
    );
    assert!(edges.height <= MAX_LONG_EDGE, "{what}: {}", edges.height);
    let tokens = edges.width.div_ceil(28) * edges.height.div_ceil(28);
    assert!(tokens <= MAX_IMAGE_TOKENS, "{what}: {tokens} image tokens");
    assert!(!edges.pieces.is_empty(), "{what}: no close-up");
}

/// Every strip shows the sheet's edge: across most of its length, a beam or a
/// head over the edge aside, its lower
/// part (the sheet) is lighter than its upper part (what lies outside).
fn shows_the_edge(what: &str, edges: &SheetEdges) {
    let image = image_of(edges);
    let (mut columns, mut showing) = (0_u32, 0_u32);
    for piece in &edges.pieces {
        let [x, y, w, h] = piece.rect;
        for u in (x..x + w).step_by(4) {
            let mean = |from: u32, to: u32| {
                (from..to).map(|v| grey(&image, [u, y + v])).sum::<f64>() / f64::from(to - from)
            };
            columns += 1;
            if mean(h * 3 / 4, h) > mean(0, h / 4) + 15.0 {
                showing += 1;
            }
        }
    }
    let share = f64::from(showing) / f64::from(columns.max(1));
    assert!(
        share >= 0.6,
        "{what}: the edge shows in {share:.2} of the close-up"
    );
}

/// Every committed start-check frame is located in the frame itself, no
/// calibration fitting its 1280x720 size, and shown whole above a close-up of
/// its sheet's edges at twice the scale.
#[test]
fn every_start_check_frame_shows_its_sheets_edges_at_twice_the_scale() {
    let stale = CameraCalibration::from_json(
        &std::fs::read(root().join("tests/real-prints/cameras/core-one-2026-09-27.json"))
            .expect("the committed calibration is there"),
    )
    .expect("the committed calibration is valid");
    for file in START_CHECK_FRAMES {
        for calibration in [None, Some(&stale)] {
            let edges = made("bed-clear-check", file, calibration);
            assert_eq!(edges.located_by, LocatedBy::Frame, "{file}");
            holds_the_shape(file, &edges, 1280);
            shows_the_edge(file, &edges);
            // Panel 1 is the frame as it is: a 1280x720 frame is not rescaled.
            let image = image_of(&edges);
            let source = decoded("bed-clear-check", file);
            let off: f64 = (0..720)
                .step_by(9)
                .flat_map(|y| (0..1280).step_by(9).map(move |x| [x, y]))
                .map(|[x, y]| (grey(&image, [x, y + 32]) - grey(&source, [x, y])).abs())
                .sum::<f64>()
                / (80.0 * 143.0);
            assert!(
                off < 4.0,
                "{file}: panel 1 is {off} grey levels off the frame"
            );
        }
    }
}

/// The purge strand by the right clip, about 5 px wide in the whole frame, is
/// in the close-up on both frames that carry it, and shows there dark on the
/// lit sheet over twice as many pixels across.
#[test]
fn the_purge_strand_by_the_right_clip_is_enlarged_in_the_close_up() {
    for file in [
        "clear-03-bed-raised-2044.jpg",
        "clear-04-heating-before-first-layer-2044.jpg",
    ] {
        let edges = made("bed-clear-check", file, None);
        let image = image_of(&edges);
        for strand in STRAND {
            let near = |reach: f64| {
                edges
                    .pieces
                    .iter()
                    .flat_map(|piece| {
                        let [x, y, w, h] = piece.rect;
                        (y..y + h).flat_map(move |v| (x..x + w).map(move |u| [u, v]))
                    })
                    .filter(|at| {
                        edges
                            .source_point(*at)
                            .is_some_and(|[sx, sy]| (sx - strand[0]).hypot(sy - strand[1]) <= reach)
                    })
                    .collect::<Vec<_>>()
            };
            let on = near(1.5);
            assert!(!on.is_empty(), "{file}: {strand:?} is in no strip");
            let dark = on.iter().map(|at| grey(&image, *at)).sum::<f64>()
                / f64::from(u32::try_from(on.len()).unwrap_or(u32::MAX));
            let around: Vec<_> = near(14.0);
            let lit = around
                .iter()
                .map(|at| grey(&image, *at))
                .fold(0.0, f64::max);
            assert!(
                dark + 40.0 < lit,
                "{file}: {strand:?} at {dark} beside {lit}"
            );
        }
    }
}

/// The empty-sheet frames, at bed heights from 2 to 150 mm, are located
/// through the calibration fitted the day before; and without it, in the frame
/// itself. Either way panel 1 is the 1920x1080 frame scaled to 1280x720 and
/// the close-up is twice that scale, cut from the frame at full resolution.
#[test]
fn a_1920x1080_frame_is_located_through_its_calibration_and_without_it() {
    let calibration = calibration();
    for sheet in ["smooth-pei", "textured-pei"] {
        for z in [2, 30, 150] {
            let file = format!("{sheet}-z{z:03}.jpg");
            let through = made("empty-sheets", &file, Some(&calibration));
            assert_eq!(through.located_by, LocatedBy::Calibration, "{file}");
            holds_the_shape(&file, &through, 1920);
            assert!((through.close_up_scale - 4.0 / 3.0).abs() < 1e-9, "{file}");
            shows_the_edge(&file, &through);
            let within = made("empty-sheets", &file, None);
            assert_eq!(within.located_by, LocatedBy::Frame, "{file}");
            holds_the_shape(&file, &within, 1920);
            shows_the_edge(&file, &within);
        }
    }
}

/// A frame showing no sheet has no close-up, and a calibration whose landmarks
/// show the camera moved locates nothing: the moved frame is located in the
/// frame itself instead.
#[test]
fn no_sheet_no_close_up_and_a_moved_camera_is_not_trusted() {
    let mut black = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut black, 90)
        .encode_image(&RgbImage::new(1280, 720))
        .expect("a black frame encodes");
    let none = sheet_edges(&SheetEdgesInputs {
        frame_jpeg: &black,
        calibration: None,
    })
    .expect("a black frame decodes");
    assert!(none.is_none());

    let calibration = calibration();
    let original = decoded("empty-sheets", "smooth-pei-z030.jpg");
    let mut moved = RgbImage::new(original.width(), original.height());
    image::imageops::replace(&mut moved, &original, 40, 30);
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&moved)
        .expect("the moved frame encodes");
    let edges = sheet_edges(&SheetEdgesInputs {
        frame_jpeg: &jpeg,
        calibration: Some((&calibration, calibration.camera_snapshot_url.as_str())),
    })
    .expect("the moved frame decodes")
    .expect("the sheet is located in the moved frame itself");
    assert_eq!(edges.located_by, LocatedBy::Frame);
}
