//! Panel 1: the current frame with the current layer's whole plan drawn over
//! it, split where the job's file position stands, and the text block above
//! it saying what the drawing shows.
//!
//! Every segment the job has sent is drawn bold in its kind's colour ([`style`]):
//! walls and the like as lines, sparse infill as lines thick enough to see at
//! the panel's width, and solid and top solid infill at their own
//! extrusion width, part-transparent so the plastic's own colour shows
//! through. Every segment still to send is drawn thin and light grey under
//! them. A segment is sent once the file position has passed the end of the
//! line laying it, counted in the print's own spooled copy of its file, which
//! is the copy the printer's position counts.
//!
//! What the head or the gantry may stand over ([`Occluders`]) is drawn
//! nowhere: its edge is dotted white instead, and the text says how much of
//! the layer lies there and that none of it can be seen. No mark is drawn for
//! the head unless the printer reported where it is: the last move sent can
//! be far from it while the printer works through its queue.

use image::{GrayImage, Luma, Rgb, RgbImage};
use imageproc::drawing::{
    draw_filled_circle_mut, draw_hollow_circle_mut, draw_line_segment_mut, draw_polygon_mut,
};
use imageproc::point::Point;
use printobserver_core::{ExtrusionKind, LayerFacts};

use crate::geometry::Projected;
use crate::occlusion::Occluders;

/// The colour a segment the job has still to send is drawn in.
pub const TO_PRINT_GREY: Rgb<u8> = Rgb([215, 215, 215]);

/// The colour the edge of what the head or gantry may hide is dotted in.
pub const HIDDEN_EDGE: Rgb<u8> = Rgb([255, 255, 255]);

/// The colour a reported head position is ringed in.
pub const HEAD_MARK: Rgb<u8> = Rgb([255, 255, 255]);

/// How wide sparse infill the job has sent is drawn, in panel pixels: wide
/// enough to see at the panel's 1024 px.
pub const SPARSE_WIDTH_PX: f32 = 3.0;

/// How wide a wall, overhang, support or other line the job has sent is
/// drawn, in panel pixels.
pub const LINE_WIDTH_PX: f32 = 2.0;

/// The width drawn for an extrusion the file states none for, in millimetres.
const NOMINAL_WIDTH_MM: f64 = 0.45;

/// The colour each kind is drawn in once sent.
#[must_use]
pub const fn colour_of(kind: ExtrusionKind) -> Rgb<u8> {
    match kind {
        ExtrusionKind::Wall => Rgb([255, 40, 40]),
        ExtrusionKind::SparseInfill => Rgb([70, 140, 255]),
        ExtrusionKind::SolidInfill => Rgb([255, 214, 0]),
        ExtrusionKind::TopSolidInfill => Rgb([255, 128, 0]),
        ExtrusionKind::Support => Rgb([0, 200, 255]),
        ExtrusionKind::Bridge => Rgb([255, 0, 255]),
        ExtrusionKind::Overhang => Rgb([0, 230, 0]),
        ExtrusionKind::Other => Rgb([255, 255, 255]),
    }
}

/// How a sent segment of one kind is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stroke {
    /// A line this many panel pixels wide.
    Line(f32),
    /// The segment's own extrusion width, projected.
    Extrusion,
}

/// How a sent segment of each kind is drawn, and how opaque.
#[must_use]
pub const fn style(kind: ExtrusionKind) -> (Stroke, u8) {
    match kind {
        ExtrusionKind::SparseInfill => (Stroke::Line(SPARSE_WIDTH_PX), 230),
        ExtrusionKind::SolidInfill | ExtrusionKind::TopSolidInfill => (Stroke::Extrusion, 150),
        ExtrusionKind::Wall
        | ExtrusionKind::Bridge
        | ExtrusionKind::Overhang
        | ExtrusionKind::Support
        | ExtrusionKind::Other => (Stroke::Line(LINE_WIDTH_PX), 255),
    }
}

/// The order sent kinds are drawn in, the last on top: walls over the infill
/// they bound.
const DRAW_ORDER: [ExtrusionKind; 8] = [
    ExtrusionKind::SparseInfill,
    ExtrusionKind::SolidInfill,
    ExtrusionKind::TopSolidInfill,
    ExtrusionKind::Bridge,
    ExtrusionKind::Support,
    ExtrusionKind::Other,
    ExtrusionKind::Overhang,
    ExtrusionKind::Wall,
];

/// The colour key the text block ends with, in its order.
pub const KEY: [(&str, ExtrusionKind); 7] = [
    ("wall", ExtrusionKind::Wall),
    ("sparse", ExtrusionKind::SparseInfill),
    ("solid", ExtrusionKind::SolidInfill),
    ("top solid", ExtrusionKind::TopSolidInfill),
    ("bridge", ExtrusionKind::Bridge),
    ("support", ExtrusionKind::Support),
    ("overhang", ExtrusionKind::Overhang),
];

/// What panel 1 draws over its frame.
#[derive(Clone, Copy)]
pub(crate) struct Plan<'a> {
    /// The current layer's pieces, projected and corrected.
    pub(crate) drawn: &'a [Projected],
    /// The object layer below a support-only layer, drawn grey beneath.
    pub(crate) below: &'a [Projected],
    /// The job's file position, when known: with none, every segment is
    /// drawn as sent.
    pub(crate) file_position_bytes: Option<u64>,
    /// What may hide the nozzle's plane, when where the nozzle is can be
    /// bounded.
    pub(crate) occluders: Option<&'a Occluders>,
    /// The head's reported position, in source pixels.
    pub(crate) reported_head_px: Option<[f64; 2]>,
    /// Source pixels to panel pixels, in X and Y.
    pub(crate) scale: [f64; 2],
    /// Where a point of the nozzle's plane lands in the frame, in source
    /// pixels, through the correction when there is one.
    pub(crate) project: &'a dyn Fn([f64; 2]) -> Option<[f64; 2]>,
}

/// Whether a piece is sent at a file position.
const fn sent(piece: &Projected, position: Option<u64>) -> bool {
    match position {
        Some(position) => piece.ends_at <= position,
        None => true,
    }
}

/// What drawing panel 1 found: the share of the layer's path the head or
/// gantry may hide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Drawn {
    /// The path length under the head or gantry, in millimetres.
    pub(crate) hidden_mm: f64,
    /// The layer's whole path length, in millimetres.
    pub(crate) total_mm: f64,
}

/// A colour layer painted over a panel, with its own coverage, so that a
/// part-transparent stroke tints the frame rather than replacing it.
struct Overlay {
    /// What is painted.
    colour: RgbImage,
    /// How opaque, per pixel.
    alpha: GrayImage,
}

impl Overlay {
    /// Nothing painted over a panel of this size.
    fn over(panel: &RgbImage) -> Self {
        Self {
            colour: RgbImage::new(panel.width(), panel.height()),
            alpha: GrayImage::new(panel.width(), panel.height()),
        }
    }

    /// One stroke from `a` to `b`, `width` panel pixels wide.
    fn stroke(&mut self, a: [f32; 2], b: [f32; 2], width: f32, colour: Rgb<u8>, alpha: u8) {
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        if width <= 1.5 || length < 1e-3 {
            draw_line_segment_mut(&mut self.colour, (a[0], a[1]), (b[0], b[1]), colour);
            draw_line_segment_mut(&mut self.alpha, (a[0], a[1]), (b[0], b[1]), Luma([alpha]));
            return;
        }
        let (nx, ny) = (
            -(b[1] - a[1]) / length * width / 2.0,
            (b[0] - a[0]) / length * width / 2.0,
        );
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a panel pixel; one far off the panel is clipped by the drawing call"
        )]
        let at = |x: f32, y: f32| Point::new(x.round() as i32, y.round() as i32);
        let corners = [
            at(a[0] + nx, a[1] + ny),
            at(b[0] + nx, b[1] + ny),
            at(b[0] - nx, b[1] - ny),
            at(a[0] - nx, a[1] - ny),
        ];
        if corners[0] == corners[3] || corners[1] == corners[2] {
            draw_line_segment_mut(&mut self.colour, (a[0], a[1]), (b[0], b[1]), colour);
            draw_line_segment_mut(&mut self.alpha, (a[0], a[1]), (b[0], b[1]), Luma([alpha]));
            return;
        }
        draw_polygon_mut(&mut self.colour, &corners, colour);
        draw_polygon_mut(&mut self.alpha, &corners, Luma([alpha]));
    }

    /// A quadrilateral, its corners in panel pixels, filled.
    fn fill(&mut self, corners: [[f32; 2]; 4], colour: Rgb<u8>, alpha: u8) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a panel pixel; one far off the panel is clipped by the drawing call"
        )]
        let points = corners.map(|[x, y]| Point::new(x.round() as i32, y.round() as i32));
        if points[0] == points[3] || points[1] == points[2] {
            let (a, b) = (corners[0], corners[1]);
            draw_line_segment_mut(&mut self.colour, (a[0], a[1]), (b[0], b[1]), colour);
            draw_line_segment_mut(&mut self.alpha, (a[0], a[1]), (b[0], b[1]), Luma([alpha]));
            return;
        }
        draw_polygon_mut(&mut self.colour, &points, colour);
        draw_polygon_mut(&mut self.alpha, &points, Luma([alpha]));
    }

    /// Blend what is painted over the panel.
    fn blend(&self, panel: &mut RgbImage) {
        for ((pixel, painted), Luma([alpha])) in panel
            .pixels_mut()
            .zip(self.colour.pixels())
            .zip(self.alpha.pixels())
        {
            if *alpha == 0 {
                continue;
            }
            let a = u16::from(*alpha);
            for channel in 0..3 {
                let mixed = (u16::from(pixel.0[channel]) * (255 - a)
                    + u16::from(painted.0[channel]) * a
                    + 127)
                    / 255;
                pixel.0[channel] = u8::try_from(mixed).unwrap_or(u8::MAX);
            }
        }
    }
}

/// A source pixel in panel pixels.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a projected pixel is a few thousand at most; one far off the panel is clipped by the drawing call"
)]
fn at_panel([x, y]: [f64; 2], [sx, sy]: [f64; 2]) -> [f32; 2] {
    [(x * sx) as f32, (y * sy) as f32]
}

/// Draw panel 1's plan over its scaled frame.
pub(crate) fn draw(panel: &mut RgbImage, plan: &Plan<'_>) -> Drawn {
    let hidden = |piece: &Projected| {
        plan.occluders
            .is_some_and(|occluders| occluders.hides(piece.middle_mm))
    };
    let mut drawn = Drawn {
        hidden_mm: 0.0,
        total_mm: 0.0,
    };
    for piece in plan.drawn {
        drawn.total_mm += piece.length_mm;
        if hidden(piece) {
            drawn.hidden_mm += piece.length_mm;
        }
    }

    let mut overlay = Overlay::over(panel);
    for piece in plan.below.iter().filter(|piece| !hidden(piece)) {
        let (a, b) = (
            at_panel(piece.from, plan.scale),
            at_panel(piece.to, plan.scale),
        );
        overlay.stroke(a, b, 1.0, crate::compose::BELOW_GREY, 255);
    }
    for piece in plan
        .drawn
        .iter()
        .filter(|piece| !sent(piece, plan.file_position_bytes) && !hidden(piece))
    {
        let (a, b) = (
            at_panel(piece.from, plan.scale),
            at_panel(piece.to, plan.scale),
        );
        overlay.stroke(a, b, 1.0, TO_PRINT_GREY, 200);
    }
    for kind in DRAW_ORDER {
        let (stroke, alpha) = style(kind);
        for piece in plan.drawn.iter().filter(|piece| {
            piece.kind == kind && sent(piece, plan.file_position_bytes) && !hidden(piece)
        }) {
            let (a, b) = (
                at_panel(piece.from, plan.scale),
                at_panel(piece.to, plan.scale),
            );
            match stroke {
                Stroke::Line(width) => overlay.stroke(a, b, width, colour_of(kind), alpha),
                Stroke::Extrusion => match extrusion_corners(piece, plan) {
                    Some(corners) => overlay.fill(corners, colour_of(kind), alpha),
                    None => overlay.stroke(a, b, 1.0, colour_of(kind), alpha),
                },
            }
        }
    }
    overlay.blend(panel);
    if let Some(occluders) = plan.occluders {
        dot_hidden_edge(panel, plan, occluders);
    }
    if let Some(head) = plan.reported_head_px {
        mark_head(panel, at_panel(head, plan.scale));
    }
    drawn
}

/// A piece laid at its extrusion width, as the four corners of that strip on
/// the nozzle's plane projected into panel pixels: across the bed's own
/// millimetres, which the camera's oblique view foreshortens differently
/// from along them. Nothing when a corner does not project.
fn extrusion_corners(piece: &Projected, plan: &Plan<'_>) -> Option<[[f32; 2]; 4]> {
    let width_mm = if piece.width_mm > 0.0 {
        f64::from(piece.width_mm)
    } else {
        NOMINAL_WIDTH_MM
    };
    let [dx, dy] = piece.direction_mm;
    let (half_length, half_width) = (piece.length_mm / 2.0, width_mm / 2.0);
    let [mx, my] = piece.middle_mm;
    let corner = |along: f64, across: f64| {
        (plan.project)([mx + dx * along - dy * across, my + dy * along + dx * across])
            .map(|pixel| at_panel(pixel, plan.scale))
    };
    Some([
        corner(-half_length, half_width)?,
        corner(half_length, half_width)?,
        corner(half_length, -half_width)?,
        corner(-half_length, -half_width)?,
    ])
}

/// Dot the edge of what the head or gantry may hide, where it crosses the
/// layer's own extent: a grid over the layer's pieces on the nozzle's plane,
/// a dot on every cell hidden beside one that is not.
fn dot_hidden_edge(panel: &mut RgbImage, plan: &Plan<'_>, occluders: &Occluders) {
    /// The grid's step, in bed millimetres.
    const STEP_MM: f64 = 2.0;
    /// How far past the layer's extent the grid reaches.
    const MARGIN_MM: f64 = 6.0;
    /// The most cells along either side.
    const MOST_CELLS: u32 = 300;
    let Some(first) = plan.drawn.first() else {
        return;
    };
    let mut bounds = [
        first.middle_mm[0],
        first.middle_mm[1],
        first.middle_mm[0],
        first.middle_mm[1],
    ];
    for piece in plan.drawn {
        let [x, y] = piece.middle_mm;
        bounds = [
            bounds[0].min(x),
            bounds[1].min(y),
            bounds[2].max(x),
            bounds[3].max(y),
        ];
    }
    let span = |least: f64, most: f64| -> Vec<f64> {
        let mut cells = Vec::new();
        let mut at = least - MARGIN_MM;
        while at <= most + MARGIN_MM && cells.len() < MOST_CELLS as usize {
            cells.push(at);
            at += STEP_MM;
        }
        cells
    };
    let xs = span(bounds[0], bounds[2]);
    let ys = span(bounds[1], bounds[3]);
    let grid: Vec<Vec<bool>> = ys
        .iter()
        .map(|y| xs.iter().map(|x| occluders.hides([*x, *y])).collect())
        .collect();
    let hidden_at = |row: usize, column: Option<usize>| {
        column.and_then(|column| grid.get(row).and_then(|cells| cells.get(column)).copied())
    };
    for (row, y) in ys.iter().enumerate() {
        for (column, x) in xs.iter().enumerate() {
            if !grid[row][column] {
                continue;
            }
            let beside = [
                row.checked_sub(1).map(|r| hidden_at(r, Some(column))),
                Some(hidden_at(row + 1, Some(column))),
                Some(hidden_at(row, column.checked_sub(1))),
                Some(hidden_at(row, Some(column + 1))),
            ];
            let edge = beside.iter().any(|cell| matches!(cell, Some(Some(false))));
            if !edge {
                continue;
            }
            if let Some(pixel) = (plan.project)([*x, *y]) {
                let [px, py] = at_panel(pixel, plan.scale);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "a panel pixel; one off the panel is clipped by the drawing call"
                )]
                draw_filled_circle_mut(
                    panel,
                    (px.round() as i32, py.round() as i32),
                    1,
                    HIDDEN_EDGE,
                );
            }
        }
    }
}

/// Ring the head at its reported position.
fn mark_head(panel: &mut RgbImage, [x, y]: [f32; 2]) {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a panel pixel; one off the panel is clipped by the drawing call"
    )]
    let centre = (x.round() as i32, y.round() as i32);
    draw_hollow_circle_mut(panel, centre, 14, Rgb([0, 0, 0]));
    draw_hollow_circle_mut(panel, centre, 13, HEAD_MARK);
    draw_hollow_circle_mut(panel, centre, 12, HEAD_MARK);
}

/// The text block's lines: the layer's facts, what is hidden, and whether the
/// head is marked; the same lines a check's turn is told.
#[must_use]
pub(crate) fn lines(
    facts: Option<&LayerFacts>,
    occluded: bool,
    drawn: Drawn,
    head_marked: bool,
) -> Vec<String> {
    let mut lines = facts.map(LayerFacts::lines).unwrap_or_default();
    lines.push(hidden_line(occluded, drawn));
    lines.push(if head_marked {
        "white ring: the head where the printer reported it".to_owned()
    } else {
        "no head mark: the printer reports no head position".to_owned()
    });
    lines
}

/// What the text says of the head and gantry.
fn hidden_line(occluded: bool, drawn: Drawn) -> String {
    if !occluded {
        return "where the head and gantry stand is unknown: any of this layer may be hidden by them"
            .to_owned();
    }
    if drawn.hidden_mm <= 0.0 || drawn.total_mm <= 0.0 {
        return "the head and gantry hide none of this layer's path".to_owned();
    }
    let share = (100.0 * drawn.hidden_mm / drawn.total_mm)
        .round()
        .clamp(1.0, 100.0);
    format!(
        "hidden by head or gantry (dotted edge): {share:.0}% of this layer, not drawn, not visible"
    )
}
