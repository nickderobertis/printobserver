//! A look at the printer's image over recorded frames of the bed before a
//! print: the committed 1280x720 start-check frames, whose camera no committed
//! calibration fits, located in the frame itself; and the 2026-11-28
//! 1920x1080 empty-sheet frames, located through the calibration fitted the
//! day before and, without it, in the frame.
//!
//! What a start's bed check relies on is held on the image as decoded: the
//! whole frame above, the sheet's edges below at twice its scale, each strip
//! showing the edge with the sheet below and its surroundings above, and the
//! purge strand by the right clip on the two frames that carry one. Panel 1
//! is the frame as it is on the sheet, its edges and its clips, and dimmed
//! beyond them: a strand on the frame's side panel beside a clear sheet, which
//! the start check once held a start over, is dimmed with the rest.

use image::RgbImage;
use printobserver_panels::{
    CameraCalibration, LocatedBy, SheetEdges, SheetEdgesInputs, sheet_edges,
    sheet_edges::{DIMMED, SHOWN_UNSCALED_HEIGHT},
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

/// The white strand lying on the frame's left side panel, off the bed, beside
/// the clear smooth sheet of `bed-and-sheet-check`'s 07:56:06 frame: its
/// brightest pixels, read off the frame by hand, from (306, 476) along to
/// (338, 487) and back down to (326, 507).
const SIDE_PANEL_STRAND: [[u32; 2]; 4] = [[306, 476], [324, 481], [338, 487], [326, 507]];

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
    assert!(
        edges.height <= SHOWN_UNSCALED_HEIGHT,
        "{what}: {} tall, which the agent's harness shows scaled down",
        edges.height
    );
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
            // Every one shows each edge of its sheet but the last, whose
            // rear edge runs under parts and strands piled against it.
            assert_eq!(
                edges.outline_whole,
                !file.starts_with("not-clear-03"),
                "{file}"
            );
            is_the_frame_as_found(file, &edges, &decoded("bed-clear-check", file));
        }
    }
}

/// Panel 1 is the frame scaled as a whole frame is: where the sheet's whole
/// outline is found, as it is on the sheet, its edges and the band where its
/// clips stand, and at [`DIMMED`] of its brightness beyond them; where it is
/// not, as it is everywhere.
fn is_the_frame_as_found(what: &str, edges: &SheetEdges, source: &RgbImage) {
    let image = image_of(edges);
    let height = source.height() * 1280 / source.width();
    let scaled = if source.dimensions() == (1280, height) {
        source.clone()
    } else {
        image::imageops::resize(source, 1280, height, image::imageops::FilterType::Triangle)
    };
    let (mut kept, mut kept_off, mut dimmed, mut dimmed_off) = (0.0, 0.0, 0.0, 0.0);
    for y in (0..height).step_by(9) {
        for x in (0..1280).step_by(9) {
            let shown = grey(&image, [x, y + 32]);
            let frame = grey(&scaled, [x, y]);
            let point = [
                (f64::from(x) + 0.5) / edges.whole_scale,
                (f64::from(y) + 0.5) / edges.whole_scale,
            ];
            if edges.outline_whole && edges.outside_the_clips(point) {
                dimmed += 1.0;
                dimmed_off += (shown - frame * DIMMED).abs();
            } else {
                kept += 1.0;
                kept_off += (shown - frame).abs();
            }
        }
    }
    assert!(
        kept > 0.0 && (dimmed > 0.0) == edges.outline_whole,
        "{what}: {kept} kept, {dimmed} dimmed, the outline whole: {}",
        edges.outline_whole
    );
    assert!(
        kept_off / kept < 4.0,
        "{what}: the kept frame is {} grey levels off the frame",
        kept_off / kept
    );
    if dimmed > 0.0 {
        assert!(
            dimmed_off / dimmed < 4.0,
            "{what}: beyond the clips is {} grey levels off the dimmed frame",
            dimmed_off / dimmed
        );
    }
}

/// A sheet partly hidden by the gantry is located by its lit part alone: its
/// whole outline is not found, and panel 1 is the frame with nothing dimmed, so
/// the part of the sheet the gantry leaves in view beyond it is shown as
/// brightly as the rest. On the first frame the lit part's edge along the
/// gantry shows no step to the sheet; on the second the gantry's lit belt is
/// taken in with the band of sheet before it, every edge then showing a step,
/// and the outline is a band three times as long as it is wide. On the third
/// the gantry's beam crosses the sheet's middle, which a start was once taken
/// over as a beam over a rim.
#[test]
fn a_sheet_partly_behind_the_gantry_is_shown_with_nothing_dimmed() {
    for file in [
        "partial-smooth-pei-20261031-164529.jpg",
        "partial-textured-20261031-162215.jpg",
        "partial-textured-20261008-140612.jpg",
    ] {
        let edges = made("bed-and-sheet-check", file, None);
        assert!(
            !edges.outline_whole,
            "{file}: its outline is taken as whole"
        );
        is_the_frame_as_found(file, &edges, &decoded("bed-and-sheet-check", file));
    }
}

/// A clear textured sheet whose lower right is blown to white by glare beside
/// the connector shows its whole outline: glare is lit sheet, and hides none of
/// it, so panel 1 is dimmed beyond it as beyond any whole sheet.
#[test]
fn a_clear_sheet_under_glare_shows_its_whole_outline() {
    let file = "clear-textured-20261010-061436.jpg";
    let edges = made("bed-and-sheet-check", file, None);
    assert!(
        edges.outline_whole,
        "{file}: its whole outline is not found"
    );
    is_the_frame_as_found(file, &edges, &decoded("bed-and-sheet-check", file));
}

/// A strand on the frame's side panel beside a clear sheet lies beyond the
/// sheet and its clips, and panel 1 dims it; the sheet itself, and the clip
/// and connector at its lower-right edge, are shown as the frame shows them.
#[test]
fn a_strand_on_the_side_panel_beside_the_sheet_is_dimmed_and_the_sheet_is_not() {
    let file = "clear-smooth-pei-20261007-075606.jpg";
    let edges = made("bed-and-sheet-check", file, None);
    let source = decoded("bed-and-sheet-check", file);
    assert!(
        edges.outline_whole,
        "{file}: its whole outline is not found"
    );
    is_the_frame_as_found(file, &edges, &source);
    let image = image_of(&edges);
    for [x, y] in SIDE_PANEL_STRAND {
        let point = [f64::from(x) + 0.5, f64::from(y) + 0.5];
        assert!(edges.outside_the_clips(point), "{file}: ({x}, {y}) is kept");
        let (shown, frame) = (grey(&image, [x, y + 32]), grey(&source, [x, y]));
        assert!(
            shown < frame * DIMMED + 6.0 && shown + 40.0 < frame,
            "{file}: ({x}, {y}) shown at {shown} of {frame}"
        );
    }
    // The sheet's centre, and the clip and connector block at its lower right.
    for point in [[640.0, 420.0], [950.0, 500.0], [985.0, 440.0]] {
        assert!(
            !edges.outside_the_clips(point),
            "{file}: {point:?} is dimmed"
        );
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

/// Where the whitened strand by the right clip lies on the frame derived from
/// clear-04: the polygon its case records the whitening inside, `1082,190
/// 1095,195 1068,252 1062,264 1050,262 1054,246`, read along its middle.
const PALE_STRAND: [[f64; 2]; 3] = [[1086.0, 196.0], [1072.0, 226.0], [1058.0, 256.0]];

/// Panel 3 shows each of the sheet's corners the frame shows, none on its
/// border, as the frame shows it, at
/// four times panel 1's scale and never under three times the frame's own,
/// on every frame a sheet is located in: the start-check frames, the frame
/// whose purge strand was whitened, and the empty sheets through their
/// calibration and without it.
#[test]
fn panel_3_shows_each_corner_of_the_sheet_enlarged_at_least_three_times() {
    let calibration = calibration();
    let mut every: Vec<(String, SheetEdges, u32)> = START_CHECK_FRAMES
        .iter()
        .chain(&["recolour-clear-04-white-purge-strand-2044.jpg"])
        .map(|file| {
            (
                (*file).to_owned(),
                made("bed-clear-check", file, None),
                1280,
            )
        })
        .collect();
    for sheet in ["smooth-pei", "textured-pei"] {
        for z in [2, 30, 150] {
            let file = format!("{sheet}-z{z:03}.jpg");
            every.push((
                format!("{file} calibrated"),
                made("empty-sheets", &file, Some(&calibration)),
                1920,
            ));
            every.push((file.clone(), made("empty-sheets", &file, None), 1920));
        }
    }
    for (what, edges, frame_width) in &every {
        holds_the_shape(what, edges, *frame_width);
        assert!(
            (1..=4).contains(&edges.corners.len()),
            "{what}: {} corners",
            edges.corners.len()
        );
        assert!(
            edges.corner_scale >= 3.0 - 1e-9
                && edges.corner_scale >= 4.0 * edges.whole_scale - 1e-9,
            "{what}: panel 3 at {} frame pixels a pixel",
            edges.corner_scale
        );
        let image = image_of(edges);
        let below_the_close_up = edges
            .pieces
            .iter()
            .map(|piece| piece.rect[1] + piece.rect[3])
            .max()
            .unwrap_or(0);
        for view in &edges.corners {
            let [x, y, w, h] = view.rect;
            assert!(y > below_the_close_up && x + w <= edges.width, "{what}");
            // A corner on the frame's border is where the sheet leaves the
            // frame, and is shown no view of its own.
            let margin = 8.0 * f64::from(*frame_width) / 1280.0;
            let height = f64::from(*frame_width) * 9.0 / 16.0;
            assert!(
                view.corner[0] >= margin
                    && view.corner[1] >= margin
                    && view.corner[0] <= f64::from(*frame_width) - margin
                    && view.corner[1] <= height - margin,
                "{what}: the {} corner at {:?} is on the frame's border",
                view.name,
                view.corner
            );
            assert!(y + h <= edges.height, "{what}");
            // The corner itself is in its view, and the view is the frame
            // there: the pixel showing the corner is the frame's own colour.
            let shown =
                [0, 1].map(|axis| (view.corner[axis] - view.origin[axis]) * edges.corner_scale);
            assert!(
                shown[0] > 0.0
                    && shown[1] > 0.0
                    && shown[0] < f64::from(w)
                    && shown[1] < f64::from(h),
                "{what}: the {} corner is outside its view at {shown:?}",
                view.name
            );
        }
        let source = match what.split(' ').next() {
            Some(file) if *frame_width == 1280 => decoded("bed-clear-check", file),
            Some(file) => decoded("empty-sheets", file),
            None => unreachable!(),
        };
        views_are_the_frame(what, edges, &image, &source);
    }
}

/// Every corner's view is the frame cut at full resolution: its pixels match
/// the frame at the points they name.
fn views_are_the_frame(what: &str, edges: &SheetEdges, image: &RgbImage, source: &RgbImage) {
    let (mut off, mut count) = (0.0, 0.0);
    for view in &edges.corners {
        let [x, y, w, h] = view.rect;
        for v in (0..h).step_by(23) {
            for u in (0..w).step_by(23) {
                let [sx, sy] = edges
                    .corner_source_point([x + u, y + v])
                    .expect("a view's pixel names a frame point");
                if sx < 1.0
                    || sy < 1.0
                    || sx >= f64::from(source.width() - 1)
                    || sy >= f64::from(source.height() - 1)
                {
                    continue;
                }
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "a point inside the frame, checked just above"
                )]
                let at = [sx as u32, sy as u32];
                off += (grey(image, [x + u, y + v]) - grey(source, at)).abs();
                count += 1.0;
            }
        }
    }
    assert!(
        count > 0.0 && off / count < 12.0,
        "{what}: panel 3 is {} grey levels off the frame",
        off / count
    );
}

/// The bed-and-sheet frames' pictures, a part-hidden sheet's among them, are
/// held to the same shape, within the height the agent's harness shows an
/// image unscaled.
#[test]
fn every_bed_and_sheet_picture_holds_the_shape() {
    for file in [
        "clear-smooth-pei-20261007-075606.jpg",
        "clear-textured-20261010-061436.jpg",
        "partial-smooth-pei-20261031-164529.jpg",
        "partial-textured-20261008-140612.jpg",
        "partial-textured-20261031-162215.jpg",
    ] {
        let edges = made("bed-and-sheet-check", file, None);
        let width = decoded("bed-and-sheet-check", file).width();
        holds_the_shape(file, &edges, width);
    }
}

/// The pale strand by the right clip — whitened, so it differs from the sheet
/// by a few grey levels — lies inside the upper-right corner's view, which
/// shows it at least three times its size in the frame; on clear-02's clear
/// bed the same corner is shown just as close.
#[test]
fn the_pale_strand_by_the_right_clip_is_inside_a_corner_view() {
    let pale = made(
        "bed-clear-check",
        "recolour-clear-04-white-purge-strand-2044.jpg",
        None,
    );
    let holding = |point: [f64; 2]| -> Vec<&'static str> {
        pale.corners
            .iter()
            .filter(|view| {
                let [_, _, w, h] = view.rect;
                let at = [0, 1].map(|axis| (point[axis] - view.origin[axis]) * pale.corner_scale);
                at[0] >= 0.0 && at[1] >= 0.0 && at[0] < f64::from(w) && at[1] < f64::from(h)
            })
            .map(|view| view.name)
            .collect()
    };
    // The whole strand is in one view, the right-hand corner's at the clip.
    let first = holding(PALE_STRAND[0]);
    assert_eq!(first.len(), 1, "{first:?}");
    for point in PALE_STRAND {
        assert_eq!(holding(point), first, "{point:?}");
    }
    let view = pale
        .corners
        .iter()
        .find(|view| view.name == first[0])
        .expect("the view is there");
    assert!(
        view.corner[0] > 1000.0 && view.corner[1] < 260.0,
        "{:?} is not the corner by the right clip",
        view.corner
    );
    assert!(pale.corner_scale >= 3.0, "{}", pale.corner_scale);
    let clear = made("bed-clear-check", "clear-02-bed-raised-1921.jpg", None);
    let names = |edges: &SheetEdges| {
        edges
            .corners
            .iter()
            .map(|view| view.name)
            .collect::<Vec<_>>()
    };
    assert!(names(&clear).contains(&first[0]), "{:?}", names(&clear));
    assert!((clear.corner_scale - pale.corner_scale).abs() < 1e-9);
}

/// A frame whose sheet runs past its edge is told how far, measured: the
/// raised bed of clear-02 has its far corner past the top of the frame, a few
/// centimetres along each edge and a few per cent of the sheet. A frame that
/// holds the whole sheet is told nothing, and neither is one whose sheet's
/// whole outline is not found, whose label already says sheet is hidden.
#[test]
fn sheet_past_the_frame_is_measured_and_none_is_said_where_there_is_none() {
    let raised = made("bed-clear-check", "clear-02-bed-raised-1921.jpg", None);
    let line = raised
        .past_frame_line()
        .expect("clear-02's far corner runs past the frame");
    assert!(
        line.starts_with("SHEET PAST THE FRAME: top corner, about "),
        "{line}"
    );
    let top = raised
        .past_frame
        .iter()
        .find(|past| past.name == "top")
        .expect("the top corner is measured");
    assert!(
        top.corner[1] < 0.0,
        "{:?} is not above the frame",
        top.corner
    );
    assert!(
        top.legs_mm.iter().all(|leg| (20.0..80.0).contains(leg)) && top.share < 0.05,
        "{top:?}"
    );
    for (what, sheet, past) in [
        (
            "a sheet the frame holds whole",
            [[440, 160], [840, 160], [840, 560], [440, 560]],
            false,
        ),
        (
            "a sheet whose top corner the frame cuts off",
            [[640, -60], [940, 300], [640, 660], [340, 300]],
            true,
        ),
    ] {
        let drawn = drawn_sheet(sheet);
        let edges = sheet_edges(&SheetEdgesInputs {
            frame_jpeg: &drawn,
            calibration: None,
        })
        .expect("the drawn frame decodes")
        .unwrap_or_else(|| panic!("{what}: no sheet located"));
        assert!(edges.outline_whole, "{what}: no whole outline");
        assert_eq!(
            edges.past_frame_line().is_some(),
            past,
            "{what}: {:?}",
            edges.past_frame
        );
    }
    let hidden = made(
        "bed-and-sheet-check",
        "partial-textured-20261031-162215.jpg",
        None,
    );
    assert_eq!(hidden.past_frame_line(), None);
}

/// A 1280x720 frame of a lit grey sheet with these corners on a dark printer.
fn drawn_sheet(corners: [[i32; 2]; 4]) -> Vec<u8> {
    let mut frame = RgbImage::from_pixel(1280, 720, image::Rgb([20, 20, 20]));
    let points: Vec<imageproc::point::Point<i32>> = corners
        .iter()
        .map(|[x, y]| imageproc::point::Point::new(*x, *y))
        .collect();
    imageproc::drawing::draw_polygon_mut(&mut frame, &points, image::Rgb([190, 190, 190]));
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&frame)
        .expect("the drawn frame encodes");
    jpeg
}
