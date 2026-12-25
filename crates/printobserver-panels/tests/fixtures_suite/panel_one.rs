//! Panel 1's whole plan of the current layer: each extrusion kind in its own
//! colour, solid and top solid infill at their extrusion width, the split at
//! what the job has sent, the lines the turn is told of it, what the head
//! hides, and no head mark without a reported position.
//!
//! The kinds, widths and split are drawn from `gcode/panel-one-kinds.gcode`,
//! a three-layer slice written for this, read through the real index builder
//! and its spool, over a plain grey frame of the calibration's size, so a
//! drawn colour is read against nothing but the drawing. What the head hides
//! is read on recorded frames with the head over the part, and what the
//! gantry hides on a recorded frame with the gantry across the bed.

use image::{Rgb, RgbImage, imageops::FilterType};
use printobserver_core::{ExtrusionKind, GcodeIndex, LayerRef, LayerToolpath};
use printobserver_panels::compose::{PANEL_HEIGHT, PANEL_WIDTH, panel_top};
use printobserver_panels::occlusion::{HEAD_HALF_WIDTH_MM, QUEUED_MOVES};
use printobserver_panels::{
    CameraCalibration, CheckImage, CheckImageInputs, Occluders, ViewCorrection, compose_check_image,
};
use printobserver_types::Timestamp;

use crate::support::{
    calibration, calibration_of, decoded, frame, index, recorded_position, snapshot_url, spooled,
};

/// The fixture slice's case name.
const KINDS: &str = "panel-one-kinds";

/// The grey of the plain frame the fixture is drawn over.
const GREY: u8 = 96;

/// A plain grey frame of the calibration's size.
fn grey_frame(calibration: &CameraCalibration) -> Vec<u8> {
    let [w, h] = calibration.image_size_px;
    let image = RgbImage::from_pixel(w, h, Rgb([GREY, GREY, GREY]));
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
        .encode_image(&image)
        .expect("the grey frame encodes");
    jpeg
}

/// What one composition is asked beyond the fixture's layer.
#[derive(Default)]
struct Asked<'a> {
    /// The job's file position.
    position: Option<u64>,
    /// Where the plan has had the nozzle.
    trail: &'a [[f64; 2]],
    /// A reported head position.
    reported: Option<[f64; 2]>,
}

/// Compose the fixture's layer over the grey frame. A correction of no shift
/// stands in for a judged view, so the plain frame is not asked for the
/// landmarks a drift check reads.
fn compose_kinds(layer: usize, asked: &Asked<'_>) -> (CheckImage, LayerToolpath, f64) {
    let calibration = calibration();
    let index = index(KINDS);
    let path = index
        .layer_toolpath(LayerRef::of_index(layer))
        .expect("the layer reads back");
    let print_z = f64::from(path.z_mm);
    let facts = asked
        .position
        .and_then(|position| index.layer_facts(position, &path));
    let current = grey_frame(&calibration);
    let correction = ViewCorrection::translation([0.0, 0.0], Vec::new());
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
        print_z_mm: print_z,
        calibration: &calibration,
        correction: Some(&correction),
        file_position_bytes: asked.position,
        facts: facts.as_ref(),
        head_trail_mm: asked.trail,
        reported_head_mm: asked.reported,
    })
    .expect("the fixture's layer composes");
    (image, path, print_z)
}

/// The composite, decoded.
pub fn decode(image: &CheckImage) -> RgbImage {
    image::load_from_memory(&image.jpeg)
        .expect("the check image decodes")
        .to_rgb8()
}

/// Panel 1 of a decoded composite.
pub fn first_panel(composite: &RgbImage) -> RgbImage {
    image::imageops::crop_imm(composite, 0, panel_top(0), PANEL_WIDTH, PANEL_HEIGHT).to_image()
}

/// Where a point of the nozzle's plane lands in panel 1, in panel pixels.
fn at_panel(calibration: &CameraCalibration, [x, y]: [f64; 2], print_z: f64) -> [f64; 2] {
    let source = calibration.project(&[[x, y, print_z]], print_z, [100_000, 100_000])[0]
        .expect("the point is in front of the camera");
    [
        source[0] * f64::from(PANEL_WIDTH) / f64::from(calibration.image_size_px[0]),
        source[1] * f64::from(PANEL_HEIGHT) / f64::from(calibration.image_size_px[1]),
    ]
}

/// The panel's pixel at a point.
fn pixel(panel: &RgbImage, [x, y]: [f64; 2]) -> Rgb<u8> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a point inside the panel"
    )]
    let (x, y) = (x.round() as u32, y.round() as u32);
    *panel.get_pixel(x.min(PANEL_WIDTH - 1), y.min(PANEL_HEIGHT - 1))
}

/// The colour within one pixel of a point nearest another.
fn nearest(panel: &RgbImage, [x, y]: [f64; 2], to: Rgb<u8>) -> Rgb<u8> {
    let mut best = pixel(panel, [x, y]);
    for dx in [-1.0, 0.0, 1.0] {
        for dy in [-1.0, 0.0, 1.0] {
            let here = pixel(panel, [x + dx, y + dy]);
            if distance(here, to) < distance(best, to) {
                best = here;
            }
        }
    }
    best
}

/// How far one colour is from another, the largest channel difference.
fn distance(a: Rgb<u8>, b: Rgb<u8>) -> u8 {
    a.0.iter()
        .zip(b.0)
        .map(|(x, y)| x.abs_diff(y))
        .max()
        .unwrap_or(0)
}

/// A colour painted at an opacity over the grey frame.
fn over_grey(colour: [u8; 3], alpha: u16) -> Rgb<u8> {
    Rgb(colour.map(|channel| {
        u8::try_from((u16::from(GREY) * (255 - alpha) + u16::from(channel) * alpha) / 255)
            .expect("a channel")
    }))
}

/// The colours the task asks each kind to be drawn in once sent, written out
/// here rather than read from the crate, at the opacity each is painted:
/// solid and top solid infill part-transparent so the plastic shows.
const SENT: [(ExtrusionKind, [u8; 3], u16); 7] = [
    (ExtrusionKind::Wall, [255, 40, 40], 255),
    (ExtrusionKind::SparseInfill, [70, 140, 255], 230),
    (ExtrusionKind::SolidInfill, [255, 214, 0], 150),
    (ExtrusionKind::TopSolidInfill, [255, 128, 0], 150),
    (ExtrusionKind::Bridge, [255, 0, 255], 255),
    (ExtrusionKind::Support, [0, 200, 255], 255),
    (ExtrusionKind::Overhang, [0, 230, 0], 255),
];

/// The middle of the first segment of a kind, in bed millimetres.
fn middle_of(path: &LayerToolpath, kind: ExtrusionKind) -> [f64; 2] {
    let segment = path
        .segments
        .iter()
        .find(|segment| segment.kind == kind)
        .unwrap_or_else(|| panic!("the fixture lays {kind:?}"));
    [
        f64::midpoint(f64::from(segment.from_mm[0]), f64::from(segment.to_mm[0])),
        f64::midpoint(f64::from(segment.from_mm[1]), f64::from(segment.to_mm[1])),
    ]
}

/// Every kind the layer lays is drawn, once sent, in its own colour.
#[test]
fn each_kind_is_drawn_in_its_own_colour() {
    let calibration = calibration();
    let (image, path, print_z) = compose_kinds(0, &Asked::default());
    let first = first_panel(&decode(&image));
    for (kind, colour, alpha) in SENT {
        let at = at_panel(&calibration, middle_of(&path, kind), print_z);
        let got = pixel(&first, at);
        let want = over_grey(colour, alpha);
        assert!(
            distance(got, want) <= 30,
            "{kind:?} at {at:?} is {got:?}, not its colour {want:?}"
        );
    }
}

/// The unit normal, in panel pixels, of a line the fixture lays along the
/// bed direction `along`, at a point on it.
fn normal_at(calibration: &CameraCalibration, at: [f64; 2], along: [f64; 2], z: f64) -> [f64; 2] {
    let a = at_panel(calibration, [at[0] - along[0], at[1] - along[1]], z);
    let b = at_panel(calibration, [at[0] + along[0], at[1] + along[1]], z);
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx.hypot(dy);
    [-dy / length, dx / length]
}

/// How many panel pixels across a drawn line along the bed direction `along`
/// is at a point on it, measured along its normal in the panel: the run of
/// pixels that are not the plain grey.
fn drawn_width(
    panel: &RgbImage,
    calibration: &CameraCalibration,
    at: [f64; 2],
    along: [f64; 2],
    z: f64,
) -> f64 {
    let centre = at_panel(calibration, at, z);
    let [ux, uy] = normal_at(calibration, at, along, z);
    let painted = |step: f64| {
        distance(
            pixel(panel, [centre[0] + ux * step, centre[1] + uy * step]),
            Rgb([GREY, GREY, GREY]),
        ) > 40
    };
    let mut width = 0.0;
    for direction in [1.0, -1.0] {
        let mut step = 0.25;
        while step < 30.0 && painted(direction * step) {
            step += 0.25;
        }
        width += step;
    }
    width
}

/// A line along the bed's X.
const ALONG_X: [f64; 2] = [1.0, 0.0];

/// How many panel pixels a width on the bed spans across a line along X, along
/// the line's normal in the panel.
fn projected_width(calibration: &CameraCalibration, at: [f64; 2], z: f64, width: f64) -> f64 {
    let a = at_panel(calibration, [at[0], at[1] - width / 2.0], z);
    let b = at_panel(calibration, [at[0], at[1] + width / 2.0], z);
    let [nx, ny] = normal_at(calibration, at, ALONG_X, z);
    ((b[0] - a[0]) * nx + (b[1] - a[1]) * ny).abs()
}

/// Solid and top solid infill are drawn at their own extrusion width: the
/// fixture lays each at 0.45 mm and at 2.4 mm, and each drawn line spans what
/// its width projects to, within the JPEG's softening. Sparse infill, laid at
/// 0.45 mm, is drawn at least three pixels across, which a 1024 px panel
/// shows.
#[test]
fn solid_infill_is_drawn_at_its_width_and_sparse_infill_is_visible() {
    let calibration = calibration();
    let (image, _, z) = compose_kinds(0, &Asked::default());
    let first = first_panel(&decode(&image));
    for (x0, kind) in [
        (120.0, ExtrusionKind::SolidInfill),
        (155.0, ExtrusionKind::TopSolidInfill),
    ] {
        let mut drawn = Vec::new();
        for (y, width) in [(65.0, 0.45), (80.0, 2.4)] {
            let at = [x0 + 12.5, y];
            let got = drawn_width(&first, &calibration, at, ALONG_X, z);
            let want = projected_width(&calibration, at, z, width).max(1.0);
            assert!(
                (got - want).abs() <= 2.5,
                "{kind:?} laid {width} mm wide is drawn {got:.1} px across, not {want:.1}"
            );
            drawn.push(got);
        }
        assert!(
            drawn[1] >= drawn[0] + 3.0,
            "{kind:?}'s wide line is drawn wider than its narrow one: {drawn:?}"
        );
    }
    // The first sparse line runs from (85, 60) to (102, 85).
    let diagonal = [17.0_f64, 25.0_f64];
    let unit = [
        diagonal[0] / diagonal[0].hypot(diagonal[1]),
        diagonal[1] / diagonal[0].hypot(diagonal[1]),
    ];
    let sparse = drawn_width(&first, &calibration, [93.5, 72.5], unit, z);
    assert!(sparse >= 2.5, "sparse infill is {sparse:.1} px across");
}

/// The ten lines of the fixture's split run, each with the file offset just
/// past its line.
fn split_run(path: &LayerToolpath) -> Vec<([f64; 2], u64)> {
    path.segments
        .iter()
        .filter(|segment| {
            segment.kind == ExtrusionKind::SparseInfill && (segment.from_mm[1] - 95.0) >= -1e-3
        })
        .map(|segment| {
            (
                [
                    f64::midpoint(f64::from(segment.from_mm[0]), f64::from(segment.to_mm[0])),
                    f64::from(segment.from_mm[1]),
                ],
                segment.ends_at,
            )
        })
        .collect()
}

/// Which of the split run's lines panel 1 shows as sent, in their colour,
/// and which as still to print, thin grey.
fn split_as_drawn(position: u64) -> Vec<bool> {
    let calibration = calibration();
    let (image, path, z) = compose_kinds(
        0,
        &Asked {
            position: Some(position),
            ..Asked::default()
        },
    );
    let first = first_panel(&decode(&image));
    let sent = over_grey([70, 140, 255], 230);
    let grey = over_grey([215, 215, 215], 200);
    split_run(&path)
        .into_iter()
        .map(|(at, _)| {
            let at = at_panel(&calibration, at, z);
            if distance(nearest(&first, at, sent), sent) <= 40 {
                true
            } else {
                let got = nearest(&first, at, grey);
                assert!(
                    distance(got, grey) <= 50,
                    "a line not sent is drawn thin grey, not {got:?}"
                );
                false
            }
        })
        .collect()
}

/// The layer is split at the job's file position: the lines whose line the
/// position has passed are drawn bold in their colour and the rest thin and
/// grey, and moving the position moves the split with it.
#[test]
fn the_layer_is_split_where_the_job_stands_and_the_split_moves_with_it() {
    let (_, path, _) = compose_kinds(0, &Asked::default());
    let run = split_run(&path);
    assert_eq!(run.len(), 10, "the fixture's run is ten lines");
    let early = run[3].1;
    let late = run[7].1;
    assert_eq!(
        split_as_drawn(early),
        [
            true, true, true, true, false, false, false, false, false, false
        ]
    );
    assert_eq!(
        split_as_drawn(late),
        [true, true, true, true, true, true, true, true, false, false]
    );
    let index: std::sync::Arc<GcodeIndex> = index(KINDS);
    let facts = index
        .layer_facts(early, &path)
        .expect("the position is in a layer");
    let sent_mm: f64 = path
        .segments
        .iter()
        .filter(|segment| segment.ends_at <= early)
        .map(printobserver_core::ToolpathSegment::length_mm)
        .sum();
    assert!((facts.progress.sent_mm - sent_mm).abs() < 1e-6);
}

/// The lines the turn is told carry the layer as N of M with its Z, the
/// colour it should be, the planned change numbered from one — the next one
/// before it is made, the one just made after — what is sent and what is
/// still to print, the share sent by path length, and what each colour drawn
/// means.
#[test]
fn the_turns_lines_say_the_layer_its_colour_its_change_and_its_progress() {
    let (_, path, _) = compose_kinds(0, &Asked::default());
    let position = split_run(&path)[3].1;
    let (image, _, _) = compose_kinds(
        0,
        &Asked {
            position: Some(position),
            ..Asked::default()
        },
    );
    let text = image.text.join("\n");
    for said in [
        "layer 1/3, Z 0.20 mm, expect #000000",
        "colour change 1 next: layer 2, Z 0.40 mm, to #FFFFFF",
        "bold: wall, sparse, solid, top solid, bridge, support, overhang",
        "to print, grey: sparse; bridge just laid, overhang just laid: not judged by look yet, \
         nor wall or infill edges touching it",
        "no head mark",
        "colours, sent: red wall, blue sparse infill, yellow solid infill, \
         orange top solid, magenta bridge, cyan support, green overhang; \
         thin grey: to print; dashed: hidden",
    ] {
        assert!(text.contains(said), "{said:?} is in {text:?}");
    }
    let index = index(KINDS);
    let share = index
        .layer_facts(position, &path)
        .expect("facts")
        .progress
        .percent_sent();
    assert!((1..100).contains(&share));
    assert!(text.contains(&format!("{share}% sent by length, bold: ")));

    let second = index
        .layer_toolpath(LayerRef::of_index(1))
        .expect("the second layer");
    let after = second.segments.last().expect("segments").ends_at;
    let (image, _, _) = compose_kinds(
        1,
        &Asked {
            position: Some(after),
            ..Asked::default()
        },
    );
    let text = image.text.join("\n");
    for said in [
        "layer 2/3, Z 0.40 mm, expect #FFFFFF",
        "colour change 1 just made, to #FFFFFF",
        "100% sent by length",
        "to print, grey: nothing",
    ] {
        assert!(text.contains(said), "{said:?} is in {text:?}");
    }
}

/// A bridge or overhang the layer has yet to lay is named as not laid yet,
/// and as not judged by its look, so a turn never reads the plastic under
/// its grey line as a sagging bridge.
#[test]
fn the_turns_lines_say_a_bridge_still_to_print_is_not_laid_yet() {
    let (_, path, _) = compose_kinds(0, &Asked::default());
    let first = path.segments.first().expect("segments");
    let (image, _, _) = compose_kinds(
        0,
        &Asked {
            position: Some(first.ends_at),
            ..Asked::default()
        },
    );
    let text = image.text.join("\n");
    let said = "bridge not laid yet, overhang not laid yet: not judged by look yet";
    assert!(text.contains(said), "{said:?} is in {text:?}");
    assert!(
        !text.contains("just laid"),
        "nothing is just laid in {text:?}"
    );
    assert!(
        !text.contains("edges touching it"),
        "no edge is excused by a bridge not laid in {text:?}"
    );
}

/// No head mark is drawn when the printer reports no position: the ring a
/// reported position is marked with appears only when one is given.
#[test]
fn no_head_mark_is_drawn_without_a_reported_position() {
    let calibration = calibration();
    let head = [140.0, 125.0];
    let (unmarked, _, z) = compose_kinds(0, &Asked::default());
    let (marked, _, _) = compose_kinds(
        0,
        &Asked {
            reported: Some(head),
            ..Asked::default()
        },
    );
    let at = at_panel(&calibration, head, z);
    let ring = |panel: &RgbImage| {
        (0..32)
            .filter(|k| {
                let angle = f64::from(*k) * core::f64::consts::TAU / 32.0;
                let point = [at[0] + 12.5 * angle.cos(), at[1] + 12.5 * angle.sin()];
                distance(pixel(panel, point), Rgb([255, 255, 255])) <= 60
            })
            .count()
    };
    assert_eq!(
        ring(&first_panel(&decode(&unmarked))),
        0,
        "no ring unmarked"
    );
    assert!(
        ring(&first_panel(&decode(&marked))) >= 24,
        "a ring when reported"
    );
    assert!(
        unmarked
            .text
            .iter()
            .any(|line| line.ends_with("; no head mark: no position reported"))
    );
    assert!(
        marked
            .text
            .iter()
            .any(|line| line.ends_with("; white ring: head as reported"))
    );
}

/// Panel 2 is the close-up of the frame and nothing else: what panel 1 draws,
/// and where the job stands, change none of its pixels.
#[test]
fn panel_two_is_untouched_by_what_panel_one_draws() {
    let (_, path, _) = compose_kinds(0, &Asked::default());
    let run = split_run(&path);
    let (a, _, _) = compose_kinds(
        0,
        &Asked {
            position: Some(run[1].1),
            ..Asked::default()
        },
    );
    let (b, _, _) = compose_kinds(
        0,
        &Asked {
            position: Some(run[8].1),
            trail: &[[160.0, 100.0]],
            reported: Some([140.0, 125.0]),
        },
    );
    assert_ne!(first_panel(&decode(&a)), first_panel(&decode(&b)));
    let second = |image: &CheckImage| {
        image::imageops::crop_imm(&decode(image), 0, panel_top(1), PANEL_WIDTH, PANEL_HEIGHT)
            .to_image()
    };
    assert_eq!(
        second(&a),
        second(&b),
        "panel 2 is the same, pixel for pixel"
    );
}

/// A recorded frame with the print head standing over the part, rendered at
/// the file position its fixture records.
struct HeadOver {
    /// The case the frame is from.
    case: &'static str,
    /// The frame's file among that case's fixtures.
    file: &'static str,
    /// The head's hot end and duct in that frame, in source pixels `[x0, y0,
    /// x1, y1]`, marked by eye inside the head's own outline.
    body_px: [u32; 4],
    /// Whether the frame is composed through the correction of no shift the
    /// server recovers a shifted camera's view with, rather than checked
    /// against the calibration's landmarks.
    recovered: bool,
}

/// `jar-top-petg-healthy`'s `agent-027-obs-124858-p38.9.jpg`: the head stands
/// over the jar's top surface. It is rendered at file position 2198070, the
/// position the case recorded for that frame (`tests/fixtures/frames.json`,
/// from `tests/real-prints/jar-top-petg-healthy/case.json`).
const JAR_TOP: HeadOver = HeadOver {
    case: "jar-top-petg-healthy",
    file: "agent-027-obs-124858-p38.9.jpg",
    body_px: [880, 40, 990, 130],
    recovered: false,
};

/// `two-colour-planned-change`'s `131408-periodic_observation.jpg`, the
/// 26 Nov 2026 two-colour box at layer 10 with the head standing over it and
/// hiding it, the frame the agent once paused on as a missing part. It is
/// rendered at file position 24738, the position the case recorded for that
/// frame from its job snapshot (`tests/fixtures/frames.json`, from
/// `tests/real-prints/two-colour-planned-change/case.json`'s
/// `carry-on-with-the-head-over-the-part`). The camera had shifted since its
/// calibration, and the server recovers a frame this far above its first
/// layer with a correction of no shift (`recovery.rs`), so it is composed
/// through that.
const BOX_UNDER_HEAD: HeadOver = HeadOver {
    case: "two-colour-planned-change",
    file: "131408-periodic_observation.jpg",
    body_px: [960, 110, 1100, 200],
    recovered: true,
};

/// Compose a head-over frame with the layer at its recorded position, and
/// the plan's queued moves as the head's trail, or none.
fn compose_head_over(over: &HeadOver, trail: bool) -> CheckImage {
    let calibration = calibration();
    let index = index(over.case);
    let position = recorded_position(over.case, over.file);
    let layer = index.layer_at(position).expect("a layer");
    let path = index.layer_toolpath(layer).expect("the layer");
    let print_z = index.layer_z_mm(layer).expect("a height");
    let facts = index.layer_facts(position, &path);
    let heads = index
        .planned_heads_before(position, QUEUED_MOVES)
        .expect("the spool reads")
        .expect("a layer")
        .trail;
    let current = frame(over.case, over.file);
    let url = snapshot_url();
    let unshifted = ViewCorrection::translation([0.0, 0.0], Vec::new());
    compose_check_image(&CheckImageInputs {
        current_jpeg: &current,
        current_at: Timestamp::now(),
        camera_snapshot_url: &url,
        previous: None,
        outlines: index.object_outlines(),
        active_object: 0,
        toolpath: &path,
        object_layer_below: None,
        print_z_mm: print_z,
        calibration: &calibration,
        correction: over.recovered.then_some(&unshifted),
        file_position_bytes: Some(position),
        facts: facts.as_ref(),
        head_trail_mm: if trail { &heads } else { &[] },
        reported_head_mm: None,
    })
    .expect("the frame composes")
}

/// How many pixels of the head's body in panel 1 the drawing changed from
/// the plain scaled frame.
fn drawn_over_head(over: &HeadOver, image: &CheckImage) -> usize {
    let first = first_panel(&decode(image));
    let plain = image::imageops::resize(
        &decoded(over.case, over.file),
        PANEL_WIDTH,
        PANEL_HEIGHT,
        FilterType::Triangle,
    );
    let [x0, y0, x1, y1] = over.body_px.map(|value| value * PANEL_WIDTH / 1920);
    (x0..x1)
        .flat_map(|x| (y0..y1).map(move |y| (x, y)))
        .filter(|(x, y)| distance(*first.get_pixel(*x, *y), *plain.get_pixel(*x, *y)) > 60)
        .count()
}

/// The frame drawn unplaced and placed, and how many pixels each draws over
/// the head, after checking the placed text says what is hidden wherever
/// along the queued moves the head is, and the unplaced text that where the
/// head stands is unknown.
fn head_over_drawn(over: &HeadOver) -> (usize, usize) {
    let unplaced = compose_head_over(over, false);
    let placed = compose_head_over(over, true);
    let hidden = placed
        .text
        .iter()
        .find(|line| line.starts_with("dashed, under head/gantry wherever it is: "))
        .unwrap_or_else(|| panic!("the text says what is hidden: {:?}", placed.text));
    assert!(
        hidden.contains("%, not visible; head somewhere along queued moves X ")
            && hidden.contains("what it covers is not visible"),
        "{hidden}"
    );
    assert!(
        unplaced
            .text
            .iter()
            .any(|line| line
                .starts_with("head/gantry place unknown: any of the layer may be hidden")),
        "{:?}",
        unplaced.text
    );
    (
        drawn_over_head(over, &unplaced),
        drawn_over_head(over, &placed),
    )
}

/// Whether what is drawn over the head is drawn marked hidden: still there,
/// so a part can be held against it — at least a tenth of the pixels the bold
/// plan draws there — but thin and dashed: under half of them, the
/// JPEG's ringing around each dash counted.
fn marked_hidden(unplaced: usize, placed: usize) {
    assert!(
        unplaced >= 200,
        "unplaced, the plan is drawn bold over the head ({unplaced} pixels)"
    );
    assert!(
        placed * 10 >= unplaced && placed * 2 < unplaced,
        "placed, the plan over the head is drawn thin and dashed ({placed} pixels against {unplaced})"
    );
}

/// With the print head over the jar's top, the layer's plan under it, drawn
/// bold there when where the head stands is not known, is drawn thin and
/// dashed once the plan's queued moves place it, and the text says how much
/// of the layer may be hidden and that it is not visible.
#[test]
fn the_plan_over_the_print_head_is_drawn_marked_hidden_and_named_hidden() {
    let (unplaced, placed) = head_over_drawn(&JAR_TOP);
    marked_hidden(unplaced, placed);
}

/// With the print head standing over the 26 Nov two-colour box at layer 10,
/// the box's walls are drawn across the head's hot end while where the head
/// stands is unknown, and the whole layer is drawn thin and dashed and named
/// hidden once the plan's queued moves place it: still drawn, so a box gone
/// from under the head would show as dashes over bare sheet.
#[test]
fn the_two_colour_box_under_the_head_is_drawn_marked_hidden_and_named_hidden() {
    let (unplaced, placed) = head_over_drawn(&BOX_UNDER_HEAD);
    marked_hidden(unplaced, placed);
    let text = compose_head_over(&BOX_UNDER_HEAD, true).text;
    assert!(
        text.iter()
            .any(|line| line
                .starts_with("dashed, under head/gantry wherever it is: 100%, not visible")),
        "the whole layer is under the head: {text:?}"
    );
}

/// `jar-top-wrong-material-detach-spaghetti`'s
/// `agent-026-obs-193913-p40.2.jpg`: the jar top at layer 53 has come loose
/// and been pushed right under the head, and its plan stands back-left of it
/// over bare sheet. It is rendered at file position 1889117, the position the
/// case recorded for that frame (`tests/fixtures/frames.json`, from
/// `tests/real-prints/jar-top-wrong-material-detach-spaghetti/case.json`'s
/// `part-detached-and-moved`). The last moves sent there run around the
/// whole ring, so the head may be anywhere over it.
const DETACHED: HeadOver = HeadOver {
    case: "jar-top-wrong-material-detach-spaghetti",
    file: "agent-026-obs-193913-p40.2.jpg",
    body_px: [1040, 120, 1300, 330],
    recovered: false,
};

/// The bare sheet the left half of that frame's planned ring lies over, in
/// source pixels `[x0, y0, x1, y1]`, marked by eye between the gantry's beam
/// behind it and the head beside it.
const DETACHED_BARE_SHEET_PX: [u32; 4] = [830, 206, 1000, 366];

/// How many pixels of panel 1 inside `[x0, y0, x1, y1]` source pixels the
/// drawing changed from a frame's plain scaled copy.
fn drawn_within(over: &HeadOver, image: &CheckImage, [x0, y0, x1, y1]: [u32; 4]) -> usize {
    let first = first_panel(&decode(image));
    let plain = image::imageops::resize(
        &decoded(over.case, over.file),
        PANEL_WIDTH,
        PANEL_HEIGHT,
        FilterType::Triangle,
    );
    let (x0, x1) = (x0 * PANEL_WIDTH / 1920, x1 * PANEL_WIDTH / 1920);
    let (y0, y1) = (y0 * PANEL_HEIGHT / 1080, y1 * PANEL_HEIGHT / 1080);
    (x0..x1)
        .flat_map(|x| (y0..y1).map(move |y| (x, y)))
        .filter(|(x, y)| distance(*first.get_pixel(*x, *y), *plain.get_pixel(*x, *y)) > 60)
        .count()
}

/// Where the queued moves sweep the whole part, only what the head or gantry
/// hides wherever along them the head is, is marked hidden: the plan over
/// bare sheet beside a part that came loose is drawn as it is with no head
/// placed, not dashed, under a quarter of the ring is named hidden, and the
/// text says where the queued moves reach. Marking every place the head may be as
/// hidden dashed the whole ring here, and the check of this frame read the
/// moved part as a head in the way and kept watching.
#[test]
fn the_plan_over_bare_sheet_beside_a_moved_part_is_not_marked_hidden() {
    let unplaced = compose_head_over(&DETACHED, false);
    let placed = compose_head_over(&DETACHED, true);
    let (bold, kept) = (
        drawn_within(&DETACHED, &unplaced, DETACHED_BARE_SHEET_PX),
        drawn_within(&DETACHED, &placed, DETACHED_BARE_SHEET_PX),
    );
    assert!(
        bold >= 100,
        "the plan is drawn over the bare sheet ({bold} pixels)"
    );
    assert!(
        kept * 10 >= bold * 9,
        "placed, the plan over the bare sheet is not dashed ({kept} pixels against {bold})"
    );
    let reach = placed
        .text
        .iter()
        .find(|line| line.contains("head somewhere along queued moves X "))
        .unwrap_or_else(|| panic!("the text says where the head may be: {:?}", placed.text));
    assert!(
        reach.contains(
            "what it covers is not visible; judge plastic in view, the head seen is \
             the head: its gears, wires and the curved duct beside the nozzle are no plastic"
        ),
        "{reach}"
    );
    let share: u32 = reach
        .strip_prefix("dashed, under head/gantry wherever it is: ")
        .and_then(|rest| rest.split('%').next())
        .map_or(0, |share| share.parse().expect("a share"));
    assert!(
        share * 4 < 100,
        "under a quarter of the ring is marked hidden: {reach}"
    );
}

/// `two-colour-planned-change`'s `131006-periodic_observation.jpg`, the
/// 26 Nov 2026 two-colour box print at 13:10:06, with the gantry lowered
/// across the front of the bed. It is rendered at file position 1480, the
/// position the case recorded for that frame (`tests/fixtures/frames.json`,
/// from the print's history: the frame stored for that check), which falls
/// just past the start G-code's `G29 P9 X208 Y-2.5 W32 H4`, the probe of the
/// purge area, before the file's first layer.
///
/// No frame on this host shows the gantry across a printed part: every
/// committed frame and every capture under `print-captures` with the gantry
/// across the bed was taken while the bed was probed, before the first layer.
/// So the layer drawn is the box's first, the first layer the spool reaches
/// past 1480, and the gantry crosses where that layer will print rather than
/// over printed plastic. The server itself sends a plain frame at this
/// position (`no_layer`); the composition here is what panel 1 draws over
/// that layer. The camera had shifted since its calibration, so the frame is
/// composed through the correction of no shift, as the head-over box is.
const GANTRY_CASE: &str = "two-colour-planned-change";
/// The gantry frame's file.
const GANTRY_FILE: &str = "131006-periodic_observation.jpg";
/// The gantry's black beam in that frame, in source pixels `[x0, y0, x1,
/// y1]`, marked by eye inside the beam's own outline.
const GANTRY_BEAM_PX: [u32; 4] = [1060, 430, 1190, 475];

/// Where the plan has had the nozzle over the moves sent before a position:
/// the corners of the last probed rectangle, `G29 ... X Y W H`, read from
/// the spool copy's whole lines before it.
fn probed_before(spool: &[u8], position: u64) -> Vec<[f64; 2]> {
    let sent = &spool[..usize::try_from(position).expect("a position")];
    let sent = String::from_utf8_lossy(
        &sent[..=sent
            .iter()
            .rposition(|byte| *byte == b'\n')
            .expect("a whole line sent")],
    );
    let line = sent
        .lines()
        .rev()
        .find(|line| line.starts_with("G29 ") && line.contains(" W"))
        .expect("a probed rectangle before the position");
    let word = |letter: char| -> f64 {
        line.split_whitespace()
            .find_map(|word| word.strip_prefix(letter))
            .and_then(|value| value.parse().ok())
            .unwrap_or_else(|| panic!("{line} names {letter}"))
    };
    let ([x, y], [w, h]) = ([word('X'), word('Y')], [word('W'), word('H')]);
    vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
}

/// The gantry frame composed with the box's first layer at its recorded
/// position, with the probe's moves as the head's trail, or none.
fn compose_gantry(trail: &[[f64; 2]]) -> (CheckImage, LayerToolpath) {
    let calibration = calibration();
    let index = index(GANTRY_CASE);
    let position = recorded_position(GANTRY_CASE, GANTRY_FILE);
    assert_eq!(index.layer_at(position), None, "before the first layer");
    let path = index
        .layer_toolpath(LayerRef::of_index(0))
        .expect("the first layer reads back");
    let current = frame(GANTRY_CASE, GANTRY_FILE);
    let url = snapshot_url();
    let unshifted = ViewCorrection::translation([0.0, 0.0], Vec::new());
    let image = compose_check_image(&CheckImageInputs {
        current_jpeg: &current,
        current_at: Timestamp::now(),
        camera_snapshot_url: &url,
        previous: None,
        outlines: index.object_outlines(),
        active_object: 0,
        toolpath: &path,
        object_layer_below: None,
        print_z_mm: f64::from(path.z_mm),
        calibration: &calibration,
        correction: Some(&unshifted),
        file_position_bytes: Some(position),
        facts: None,
        head_trail_mm: trail,
        reported_head_mm: None,
    })
    .expect("the frame composes");
    (image, path)
}

/// How many pixels of panel 1 inside `[x0, y0, x1, y1]` source pixels the
/// drawing changed from the plain scaled gantry frame.
fn drawn_over_gantry(image: &CheckImage, [x0, y0, x1, y1]: [u32; 4]) -> usize {
    let first = first_panel(&decode(image));
    let plain = image::imageops::resize(
        &decoded(GANTRY_CASE, GANTRY_FILE),
        PANEL_WIDTH,
        PANEL_HEIGHT,
        FilterType::Triangle,
    );
    let (x0, x1) = (x0 * PANEL_WIDTH / 1920, x1 * PANEL_WIDTH / 1920);
    let (y0, y1) = (y0 * PANEL_HEIGHT / 1080, y1 * PANEL_HEIGHT / 1080);
    (x0..x1)
        .flat_map(|x| (y0..y1).map(move |y| (x, y)))
        .filter(|(x, y)| distance(*first.get_pixel(*x, *y), *plain.get_pixel(*x, *y)) > 60)
        .count()
}

/// What the gantry hides, on a real frame: the bed behind the gantry's beam
/// is hidden wherever along the probe's moves the head stands, no path of the
/// box's first layer is drawn over the beam, and the box's layer, in plain
/// view beyond the beam, is drawn as it is with no head placed, not marked
/// hidden, while the text says where the head may be and that what it covers
/// is not visible.
///
/// The camera stands just above the gantry and close to it in Y: the
/// committed calibration puts its centre at about (−24.8, 14.8, 129.6) mm,
/// and the gantry's box at the probe's Y reaches 125 mm up and to Y 17.5 or
/// 21.5 mm. So the gantry's box over every place the probe stands still hides
/// about two fifths of the bed from the camera, more than the beam covers in
/// the frame. Marking every place's cover rather than their common one hid
/// about nine tenths of it, the box's layer included, though the frame shows
/// the bed centre where the box prints in plain view. The 26 Nov camera had
/// also shifted since that calibration. Gantry occlusion over a printed part
/// is left to the banded-sign follow-up.
#[test]
fn the_bed_behind_the_gantry_is_hidden_and_the_layer_beyond_it_is_not() {
    let position = recorded_position(GANTRY_CASE, GANTRY_FILE);
    let trail = probed_before(&spooled(GANTRY_CASE), position);
    assert!(
        (trail[0][0] - 208.0).abs() < 1e-9 && (trail[0][1] + 2.5).abs() < 1e-9,
        "the purge area's probe: {trail:?}"
    );
    let (unplaced, path) = compose_gantry(&[]);
    let left_of_head = 208.0 - HEAD_HALF_WIDTH_MM;
    assert!(
        path.segments
            .iter()
            .all(|segment| { f64::from(segment.from_mm[0].max(segment.to_mm[0])) < left_of_head }),
        "every path of the layer is left of the head's reach"
    );

    let calibration = calibration();
    let occluders = Occluders::along(&calibration, &trail).expect("a trail");
    let [x0, y0, x1, y1] = GANTRY_BEAM_PX.map(f64::from);
    let (mut behind, mut bed, mut hidden) = (0, 0, 0);
    for x in (-10..=260).step_by(2) {
        for y in (-10..=230).step_by(2) {
            let point = [f64::from(x), f64::from(y)];
            let Some([u, v]) =
                calibration.project(&[[point[0], point[1], 0.0]], 0.0, [1920, 1080])[0]
            else {
                continue;
            };
            let hides = occluders.hides(point);
            bed += 1;
            hidden += usize::from(hides);
            if (x0..x1).contains(&u) && (y0..y1).contains(&v) {
                behind += 1;
                assert!(hides, "the bed at {point:?}, behind the beam, is hidden");
            }
        }
    }
    assert!(behind >= 20, "bed points lie behind the beam ({behind})");
    assert!(
        hidden * 2 < bed,
        "under half the bed is hidden ({hidden} of {bed})"
    );
    assert!(
        path.segments.iter().all(|segment| {
            !occluders.hides([
                f64::from(segment.from_mm[0] + segment.to_mm[0]) / 2.0,
                f64::from(segment.from_mm[1] + segment.to_mm[1]) / 2.0,
            ])
        }),
        "no path of the box's layer is hidden"
    );

    let (placed, _) = compose_gantry(&trail);
    let said = placed
        .text
        .iter()
        .find(|line| line.starts_with("head/gantry hide none of the layer wherever it is; "))
        .unwrap_or_else(|| panic!("the text says the layer is not hidden: {:?}", placed.text));
    assert!(
        said.contains("head somewhere along queued moves X 208 to 240, ")
            && said.contains("what it covers is not visible"),
        "{said}"
    );
    assert!(
        unplaced
            .text
            .iter()
            .any(|line| line
                .starts_with("head/gantry place unknown: any of the layer may be hidden")),
        "{:?}",
        unplaced.text
    );

    for image in [&unplaced, &placed] {
        assert_eq!(
            drawn_over_gantry(image, GANTRY_BEAM_PX),
            0,
            "no path is drawn over the gantry's beam"
        );
    }
    // At this position the whole layer is still to print, so it is drawn
    // thin and grey whole, placed as unplaced: nothing of it is dashed.
    let whole = [0, 0, 1920, 1080];
    let (unplaced, placed) = (
        drawn_over_gantry(&unplaced, whole),
        drawn_over_gantry(&placed, whole),
    );
    assert!(
        unplaced >= 200,
        "unplaced, the layer is drawn ({unplaced} pixels)"
    );
    assert!(
        placed * 10 >= unplaced * 9,
        "placed, the layer is not dashed ({placed} pixels against {unplaced})"
    );
}

/// The banded duplex sign of 29 Nov 2026, printed in black, white and black.
const SIGN_CASE: &str = "banded-sign-2026-11-29";
/// `091703-camera_look.jpg`: the gantry lowered across the sign's front half
/// at layer 13 (Z 2.6), the head at the back right. The camera look that
/// stored it is linked to no event that records a file position, so it is
/// rendered at 184250, interpolated by time between the two nearest events
/// that do (`tests/fixtures/frames.json`): a layer 13 position whichever
/// pair of events is taken.
const SIGN_GANTRY_FILE: &str = "091703-camera_look.jpg";
/// Rectangles inside the gantry's beam where it crosses the sign's plan in
/// that frame, in source pixels `[x0, y0, x1, y1]`, marked by eye between the
/// beam's belts and its upper edge.
const SIGN_BEAM_PX: [[u32; 4]; 3] = [
    [700, 430, 760, 490],
    [900, 330, 960, 385],
    [1100, 230, 1160, 270],
];

/// The sign's gantry frame composed at its derived position through the
/// calibration it was printed under, with the plan's queued moves as the
/// head's trail, or none; and that trail.
fn compose_sign_gantry(placed: bool) -> (CheckImage, Vec<[f64; 2]>) {
    let calibration = calibration_of(SIGN_CASE);
    let index = index(SIGN_CASE);
    let position = recorded_position(SIGN_CASE, SIGN_GANTRY_FILE);
    let layer = index.layer_at(position).expect("a layer");
    let path = index.layer_toolpath(layer).expect("the layer");
    let print_z = index.layer_z_mm(layer).expect("a height");
    let facts = index.layer_facts(position, &path);
    let heads = index
        .planned_heads_before(position, QUEUED_MOVES)
        .expect("the spool reads")
        .expect("a layer")
        .trail;
    let current = frame(SIGN_CASE, SIGN_GANTRY_FILE);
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
        print_z_mm: print_z,
        calibration: &calibration,
        correction: None,
        file_position_bytes: Some(position),
        facts: facts.as_ref(),
        head_trail_mm: if placed { &heads } else { &[] },
        reported_head_mm: None,
    })
    .expect("the frame composes");
    (image, heads)
}

/// How many pixels of panel 1 inside `[x0, y0, x1, y1]` source pixels the
/// drawing changed from the plain scaled sign frame.
fn drawn_over_sign(image: &CheckImage, [x0, y0, x1, y1]: [u32; 4]) -> usize {
    let first = first_panel(&decode(image));
    let plain = image::imageops::resize(
        &decoded(SIGN_CASE, SIGN_GANTRY_FILE),
        PANEL_WIDTH,
        PANEL_HEIGHT,
        FilterType::Triangle,
    );
    let (x0, x1) = (x0 * PANEL_WIDTH / 1920, x1 * PANEL_WIDTH / 1920);
    let (y0, y1) = (y0 * PANEL_HEIGHT / 1080, y1 * PANEL_HEIGHT / 1080);
    (x0..x1)
        .flat_map(|x| (y0..y1).map(move |y| (x, y)))
        .filter(|(x, y)| distance(*first.get_pixel(*x, *y), *plain.get_pixel(*x, *y)) > 60)
        .count()
}

/// The gantry across a printed part, on the real banded sign: where the
/// queued moves sweep the whole part, nothing is marked hidden, so the plan
/// crossing the beam is drawn as it is with no head placed, and the text says
/// that the head and gantry hide none of the layer wherever along the queued
/// moves the head is, where those moves reach, and that what they cover is
/// not visible, so the turn judges the plastic it sees.
///
/// The head and gantry standing over part of the plate is normal operation:
/// the turn judges what it can see and, when what it needs is under them,
/// watches for a later frame that shows it. Layer 13 is long lattice lines,
/// so the last [`QUEUED_MOVES`] sent reach X 11 to 239 and Y 23 to 197 mm, and
/// the places' common cover is empty. Measured on this frame at 184250, the
/// share marked hidden against the share the frame shows behind the gantry's
/// beam and the head: of the layer's plan by path length (14,749 mm, sampled
/// every 0.5 mm; 8.6% projects off the frame), 0.0% marked against 43.2%
/// shown; of the bed, a 2 mm grid over X -10 to 260 and Y -10 to 230 mm
/// (14,561 points on the frame), 0.0% marked against 38.6% shown. The beam
/// was marked by eye as the source-pixel polygon (1147,0) (1440,0) (1400,95)
/// (1200,205) (1000,325) (700,545) (450,690) (300,760) (300,380) (387,320),
/// and the head as (1440,0) (1760,0) (1740,130) (1660,200) (1620,245)
/// (1580,220) (1530,180) (1480,110). A place at the front of the queue's
/// reach alone would hide 91 to 97% of the plan, one at its back about 3%:
/// which of them the head stood at is what the queue cannot say, and the text
/// hands that to the turn rather than marking a guess.
#[test]
fn the_gantry_across_the_sign_hides_none_the_queue_sweeps_and_the_text_says_so() {
    let position = recorded_position(SIGN_CASE, SIGN_GANTRY_FILE);
    let sign = index(SIGN_CASE);
    let layer = sign.layer_at(position).expect("a layer");
    assert_eq!(
        (layer, sign.layer_z_mm(layer)),
        (LayerRef::of_index(12), Some(2.6)),
        "layer 13, Z 2.6"
    );
    let (unplaced, trail) = compose_sign_gantry(false);
    let (placed, _) = compose_sign_gantry(true);
    let occluders = Occluders::along(&calibration_of(SIGN_CASE), &trail).expect("a trail");
    let [[x0, x1], [y0, y1]] = occluders.span_mm();
    assert!(
        x0 < 20.0 && x1 > 230.0 && y0 < 30.0 && y1 > 190.0,
        "the queued moves sweep the whole sign: {:?}",
        occluders.span_mm()
    );
    let path = sign.layer_toolpath(layer).expect("the layer");
    assert!(
        path.segments.iter().all(|segment| {
            !occluders.hides([
                f64::from(segment.from_mm[0] + segment.to_mm[0]) / 2.0,
                f64::from(segment.from_mm[1] + segment.to_mm[1]) / 2.0,
            ])
        }),
        "no path of the layer is hidden at every place"
    );

    let said = placed
        .text
        .iter()
        .find(|line| line.starts_with("head/gantry hide none of the layer wherever it is; "))
        .unwrap_or_else(|| panic!("the text says none is hidden: {:?}", placed.text));
    assert!(
        said.contains("head somewhere along queued moves X 11 to 239, Y 23 to 197 mm: ")
            && said.contains(
                "what it covers is not visible; judge plastic in view, the head seen is the \
                 head: its gears, wires and the curved duct beside the nozzle are no plastic"
            ),
        "{said}"
    );
    assert!(
        unplaced
            .text
            .iter()
            .any(|line| line
                .starts_with("head/gantry place unknown: any of the layer may be hidden")),
        "{:?}",
        unplaced.text
    );

    for beam in SIGN_BEAM_PX {
        let (bold, kept) = (
            drawn_over_sign(&unplaced, beam),
            drawn_over_sign(&placed, beam),
        );
        assert!(
            bold >= 50,
            "the plan crosses the beam at {beam:?} ({bold} pixels)"
        );
        assert_eq!(
            kept, bold,
            "placed, the plan over the beam at {beam:?} is drawn as unplaced, not dashed"
        );
    }
}
