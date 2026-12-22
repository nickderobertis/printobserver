//! The image a look at the printer is shown: the whole camera frame, and
//! under it a close-up of the build sheet's edges and clips.
//!
//! Before a print starts, whether the bed is clear is judged on this image. A
//! purge strand left along the sheet's edge beside a clip is a few pixels wide
//! in the whole frame, so the edges are shown again, cut from the frame at its
//! full resolution and enlarged [`MAGNIFICATION`] times over the whole frame's
//! scale.
//!
//! 1. Panel 1 is the whole frame, scaled to fit [`WHOLE_FRAME_WIDTH`] by
//!    [`crate::WHOLE_FRAME_HEIGHT`] exactly as [`crate::whole_frame`] scales
//!    it, nothing drawn, and — where the sheet's whole outline is found —
//!    everything farther outside it than its clips stand dimmed to
//!    [`DIMMED`] of its brightness: the sheet, its edges and the band
//!    [`OUTSIDE_PX`] beyond them, where the clips stand, are the frame as it
//!    is. Only what lies on the sheet or its clips counts, and a strand on the
//!    frame's side panel beside it is no debris. The whole outline is found
//!    when it is about as long as it is wide, as the sheet is from this
//!    camera, and every edge of it shows the sheet lighter than what lies
//!    beyond ([`SheetEdges::outline_whole`]). A sheet partly behind the
//!    gantry is located by its lit part alone: a band of the sheet, whose
//!    edge along the gantry shows no such step or, where the gantry's lit
//!    belt is taken in with it, which is far longer than it is wide. Dimming
//!    beyond it would dim the sheet the gantry leaves in view on its far
//!    side, so such a frame is shown as it is.
//! 2. Panel 2 is each edge of the sheet unrolled into a strip: the band
//!    [`OUTSIDE_PX`] outside the edge to [`INSIDE_PX`] inside it, turned so the
//!    outside is up and the sheet down, never mirrored, labelled by which way
//!    the edge faces in the frame. The strips run on in rows of the whole
//!    frame's width.
//! 3. Panel 3 is each of the sheet's corners the frame shows, where its clips
//!    stand, as the frame shows it — not unrolled, nothing turned — enlarged
//!    [`CORNER_MAGNIFICATION`] times over the whole frame's scale and never to
//!    less than [`CORNER_MIN_FRAME_SCALE`] times the frame's own size, in one
//!    row, the image kept within [`SHOWN_UNSCALED_HEIGHT`]. A corner on the
//!    frame's border is where the sheet runs out of the frame, and has none,
//!    unless every corner is, when each is shown. A pale strand by a clip differs from the sheet by a few grey
//!    levels and no hue, less than a clear sheet varies by, so nothing compared
//!    can mark it; seen this close it is a band with edges along the rim,
//!    where a clear sheet shows only its own printed marks. Each view reaches
//!    from its corner into the sheet, the way the corner points, so it runs
//!    along both edges from the corner, where a strand lying along the rim
//!    runs.
//!
//! Where the sheet's whole outline is found and the sheet runs past the frame,
//! a line at the image's foot says how far, in millimetres
//! ([`PastFrame`]).
//!
//! The sheet is located from the camera's calibration where one is given and
//! fits the frame ([`LocatedBy::Calibration`]): the frame is its size and
//! stream, its landmarks show no move, and a committed sheet's outline is fitted
//! to the frame's edges at some bed height. Otherwise it is located in the frame
//! itself ([`LocatedBy::Frame`]): the largest smooth, lit region of the frame,
//! taken as its convex hull, so a strand lying along the edge falls inside the
//! hull rather than bending it. A frame in which neither finds a sheet has no
//! close-up, and its look is shown the whole frame alone.

use image::imageops::FilterType;
use image::{Rgb, RgbImage};
use imageproc::drawing::draw_filled_rect_mut;
use imageproc::rect::Rect;

use crate::calibration::CameraCalibration;
use crate::compose::decode;
use crate::error::ComposeError;
use crate::sheet::{blurred, calibrated_outline};
use crate::text::draw_text;
use crate::whole_frame::{WHOLE_FRAME_WIDTH, scaled_size};

mod past_frame;

pub use past_frame::PastFrame;

/// How many times larger the close-up shows the frame than panel 1 does.
pub const MAGNIFICATION: f64 = 2.0;

/// How many times larger panel 3 shows each corner than panel 1 does.
pub const CORNER_MAGNIFICATION: f64 = 4.0;

/// The least panel 3 enlarges a corner over the frame's own pixels, whatever
/// the frame's size.
pub const CORNER_MIN_FRAME_SCALE: f64 = 3.0;

/// The widest a corner's view in panel 3 is, in image pixels: two to a row of
/// the whole frame's width. Every view the frame shows is in one row, so three
/// or four are narrower.
pub const CORNER_VIEW_WIDTH: u32 = 634;

/// The tallest and shortest a corner's view is, in image pixels: as tall as the
/// image has room for under [`SHOWN_UNSCALED_HEIGHT`], within these.
pub const CORNER_VIEW_HEIGHTS: [u32; 2] = [311, 430];

/// The tallest the image is made: the long side the supervising agent's
/// harness shows an image at without scaling it down. Claude Code's file read
/// shows a 1280x2396 image at 1068x2000, which would undo a sixth of every
/// panel's enlargement.
pub const SHOWN_UNSCALED_HEIGHT: u32 = 2000;

/// Where in its view a corner pointing straight out of one side is placed, as a
/// share of the view from that side: the rest reaches into the sheet.
const CORNER_AT: f64 = 0.2;

/// How far outside the located edge each strip reaches, in pixels of a frame
/// [`WHOLE_FRAME_WIDTH`] wide, scaled with the frame's width: far enough for a
/// clip standing on the edge.
pub const OUTSIDE_PX: f64 = 36.0;

/// How far inside the located edge each strip reaches, in the same pixels:
/// far enough for a strand lying along the edge, and for the edge itself where
/// the frame's own location of it falls short of the rim.
pub const INSIDE_PX: f64 = 36.0;

/// The share of its brightness panel 1 keeps beyond the sheet and its clips:
/// dim enough to read as outside, light enough that the frame still shows
/// where the sheet sits in the printer.
pub const DIMMED: f64 = 0.35;

/// How far either side of a located edge its step is read, in pixels of a
/// frame [`WHOLE_FRAME_WIDTH`] wide: from just off the rim, so the rim's own
/// shading is read by neither band, to about a clip's reach.
const STEP_BAND_PX: [f64; 2] = [6.0, 30.0];

/// How much lighter, in grey levels, the sheet's side of an edge is than
/// what lies beyond for the edge to show there.
const STEP_GREY: f64 = 15.0;

/// The least share of an edge's samples that must show it for the outline to
/// be the sheet's whole one: every clear sheet the start-check frames carry
/// shows each edge over at least three quarters of it, a beam or a clip
/// aside, and the gantry's edge across a part-hidden sheet in none of it.
const STEP_SHOWN_FROM: f64 = 0.5;

/// Every how many of an edge's points its step is read at.
const STEP_EVERY: usize = 4;

/// The longest, over its width, the outline's smallest enclosing rectangle may
/// be for it to be the sheet's whole one: every whole sheet in the start-check
/// and empty-sheet frames is at most 1.18 times as long as it is wide, and the
/// lit band of every part-hidden one at least 1.74 times.
const MAX_WHOLE_ASPECT: f64 = 1.4;

/// The tallest the image may be: the long edge the supervising model takes an
/// image at without scaling it down.
pub const MAX_HEIGHT: u32 = 2576;

/// The band each panel's label is written in.
const BAND_HEIGHT: u32 = 32;

/// The band above each row of strips their labels are written in.
const ROW_LABEL_HEIGHT: u32 = 22;

/// The space between two strips in one row, and between two rows.
const GAP_PX: u32 = 12;

/// The narrowest piece a strip is begun with in a row: room for its label.
const MIN_PIECE_PX: u32 = 160;

/// The width the frame is located in when located in the frame itself.
const WORK_WIDTH: u32 = 320;

/// The blur the located-in-frame grey is read through, in working pixels.
const WORK_BLUR_SIGMA: f64 = 2.0;

/// The gradient, in grey levels per working pixel, below which a working pixel
/// is smooth: the sheet's own shading and a textured sheet's grain stay under
/// it, and its rim does not.
const SMOOTH_BELOW: f64 = 4.0;

/// The dimmest a region may be on average and still be a sheet: the frame's
/// black surroundings are smooth too.
const LIT_FROM: f64 = 60.0;

/// The least share of the frame a sheet located in the frame covers.
const MIN_SHARE: f64 = 0.05;

/// The least share of its hull the region must fill: a region far from
/// convex is not a sheet, and its hull would close over what is not.
const MIN_FILL: f64 = 0.75;

/// How far inside the frame's border, in pixels of a frame
/// [`WHOLE_FRAME_WIDTH`] wide, an edge must lie to be shown: a hull running
/// along the border is the frame's edge, not the sheet's.
const BORDER_PX: f64 = 8.0;

/// The shortest run of edge shown, in the same pixels.
const MIN_RUN_PX: f64 = 40.0;

/// How far along the edge either side its direction is read over, in samples.
const TANGENT_REACH: usize = 12;

/// The most corners the hull is reduced to before its four are chosen.
const MAX_CORNER_CANDIDATES: usize = 40;

/// The JPEG quality the image is written at.
const QUALITY: u8 = 90;

/// The label bands' background.
const BAND: Rgb<u8> = Rgb([24, 24, 24]);

/// The label text.
const TEXT: Rgb<u8> = Rgb([235, 235, 235]);

/// What a strip shows where it reaches outside the frame.
const OFF_FRAME: Rgb<u8> = Rgb([32, 32, 32]);

/// How the sheet was located.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocatedBy {
    /// From the camera's calibration, which fits the frame.
    Calibration,
    /// From the frame itself.
    Frame,
}

/// What the image is made from.
#[derive(Debug, Clone, Copy)]
pub struct SheetEdgesInputs<'a> {
    /// The frame.
    pub frame_jpeg: &'a [u8],
    /// The camera's calibration and the snapshot URL the frame came from,
    /// when a calibration is configured.
    pub calibration: Option<(&'a CameraCalibration, &'a str)>,
}

/// One edge's strip: its centre line in frame pixels, one sample a pixel apart,
/// and the outward normal at each.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeStrip {
    /// Which way the edge faces in the frame, as its label says.
    pub name: &'static str,
    /// The located edge, in frame pixels.
    pub points: Vec<[f64; 2]>,
    /// The outward normal at each point, unit length.
    pub normals: Vec<[f64; 2]>,
}

/// One piece of a strip where the image places it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    /// The strip, an index into [`SheetEdges::strips`].
    pub strip: usize,
    /// How far along its strip the piece starts, in image pixels.
    pub from_px: u32,
    /// Where it is in the image: `[x, y, width, height]`.
    pub rect: [u32; 4],
}

/// One corner's view in panel 3.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CornerView {
    /// Which way the corner points from the sheet's middle, as its label says.
    pub name: &'static str,
    /// The located corner, in frame pixels.
    pub corner: [f64; 2],
    /// The frame point at the view's top-left.
    pub origin: [f64; 2],
    /// Where it is in the image: `[x, y, width, height]`.
    pub rect: [u32; 4],
}

/// The image, and where each of its close-up's pixels comes from.
#[derive(Debug, Clone, PartialEq)]
pub struct SheetEdges {
    /// The JPEG.
    pub jpeg: Vec<u8>,
    /// Its width: panel 1's.
    pub width: u32,
    /// Its height.
    pub height: u32,
    /// How the sheet was located.
    pub located_by: LocatedBy,
    /// Panel 1's pixels per frame pixel.
    pub whole_scale: f64,
    /// The close-up's pixels per frame pixel: [`MAGNIFICATION`] times
    /// `whole_scale`.
    pub close_up_scale: f64,
    /// The located sheet's outline, a convex polygon in frame pixels.
    pub outline: Vec<[f64; 2]>,
    /// Every edge shown.
    pub strips: Vec<EdgeStrip>,
    /// Where each piece of each strip is.
    pub pieces: Vec<Piece>,
    /// How far outside the edge each strip reaches, in frame pixels.
    pub outside_px: f64,
    /// Whether the outline is the sheet's whole one, every edge of it showing
    /// the sheet lighter than what lies beyond: panel 1 is dimmed beyond the
    /// sheet and its clips exactly when it is.
    pub outline_whole: bool,
    /// Panel 3's pixels per frame pixel: [`CORNER_MAGNIFICATION`] times
    /// `whole_scale`, and never less than [`CORNER_MIN_FRAME_SCALE`].
    pub corner_scale: f64,
    /// Each of the sheet's corners the frame shows, in panel 3.
    pub corners: Vec<CornerView>,
    /// Each stretch of the sheet past the frame, measured where the sheet's
    /// whole outline is found: written under panel 3, and nothing where the
    /// frame holds the sheet whole.
    pub past_frame: Vec<PastFrame>,
}

impl SheetEdges {
    /// The line written at the image's foot saying how much of the sheet runs
    /// past the frame; nothing where none does.
    #[must_use]
    pub fn past_frame_line(&self) -> Option<String> {
        (!self.past_frame.is_empty()).then(|| {
            let said: Vec<String> = self.past_frame.iter().map(PastFrame::said).collect();
            format!("SHEET PAST THE FRAME: {}", said.join("; "))
        })
    }

    /// The frame point one pixel of panel 3 shows; nothing for a pixel outside
    /// every corner's view.
    #[must_use]
    pub fn corner_source_point(&self, at: [u32; 2]) -> Option<[f64; 2]> {
        let view = self.corners.iter().find(|view| {
            let [x, y, w, h] = view.rect;
            (x..x + w).contains(&at[0]) && (y..y + h).contains(&at[1])
        })?;
        Some([
            view.origin[0] + (f64::from(at[0] - view.rect[0]) + 0.5) / self.corner_scale,
            view.origin[1] + (f64::from(at[1] - view.rect[1]) + 0.5) / self.corner_scale,
        ])
    }

    /// The frame point one pixel of the close-up shows; nothing for a pixel
    /// outside every strip.
    #[must_use]
    pub fn source_point(&self, at: [u32; 2]) -> Option<[f64; 2]> {
        let piece = self.pieces.iter().find(|piece| {
            let [x, y, w, h] = piece.rect;
            (x..x + w).contains(&at[0]) && (y..y + h).contains(&at[1])
        })?;
        let strip = &self.strips[piece.strip];
        let along = f64::from(at[0] - piece.rect[0] + piece.from_px) + 0.5;
        let down = f64::from(at[1] - piece.rect[1]) + 0.5;
        Some(strip_point(
            strip,
            along / self.close_up_scale,
            self.outside_px - down / self.close_up_scale,
        ))
    }

    /// Whether a frame point lies farther outside the sheet than its clips
    /// stand, which panel 1 dims where the outline is the sheet's whole one.
    #[must_use]
    pub fn outside_the_clips(&self, point: [f64; 2]) -> bool {
        beyond(&self.outline, point) > self.outside_px
    }
}

/// The whole frame and the close-up of its sheet's edges, as one image.
///
/// # Errors
///
/// [`ComposeError::Undecodable`] for a frame that is no JPEG, and
/// [`ComposeError::Encode`] when the image cannot be encoded. A frame on which
/// no sheet is located is no error: it is answered as nothing.
pub fn sheet_edges(inputs: &SheetEdgesInputs<'_>) -> Result<Option<SheetEdges>, ComposeError> {
    let frame = decode(inputs.frame_jpeg)?;
    let calibrated = inputs
        .calibration
        .and_then(|(calibration, url)| calibrated_outline(&frame, url, calibration));
    let (points, located_by) = match calibrated {
        Some(points) => (points, LocatedBy::Calibration),
        None => match outline_in_frame(&frame) {
            Some(points) => (points, LocatedBy::Frame),
            None => return Ok(None),
        },
    };
    let outline = clockwise(convex_hull(&points));
    if outline.len() < 4 {
        return Ok(None);
    }
    let size = [frame.width(), frame.height()];
    let per_width = f64::from(size[0]) / f64::from(WHOLE_FRAME_WIDTH);
    let strips = strips_of(&outline, size, per_width);
    if strips.is_empty() {
        return Ok(None);
    }
    let (whole_width, whole_height) = scaled_size(size[0], size[1]);
    let whole_scale = f64::from(whole_width) / f64::from(size[0]);
    let close_up_scale = MAGNIFICATION * whole_scale;
    let outside_px = OUTSIDE_PX * per_width;
    let strip_height = pixels((OUTSIDE_PX + INSIDE_PX) * per_width * close_up_scale);
    let top = 2 * BAND_HEIGHT + whole_height;
    let pieces = laid_out(&strips, close_up_scale, whole_width, top, strip_height);
    let third = pieces
        .iter()
        .map(|piece| piece.rect[1] + piece.rect[3])
        .max()
        .unwrap_or(top)
        + GAP_PX;
    let outline_whole =
        aspect(&outline) <= MAX_WHOLE_ASPECT && shows_every_edge(&frame, &strips, per_width);
    let past_frame = if outline_whole {
        past_frame::past_frame(&outline, size, per_width)
    } else {
        Vec::new()
    };
    let reserve = if past_frame.is_empty() {
        0
    } else {
        BAND_HEIGHT
    };
    let corner_scale = (CORNER_MAGNIFICATION * whole_scale).max(CORNER_MIN_FRAME_SCALE);
    let corners = corner_views(
        &outline,
        size,
        per_width,
        corner_scale,
        [third + BAND_HEIGHT, reserve],
    );
    let height = corners
        .iter()
        .map(|view| view.rect[1] + view.rect[3])
        .max()
        .unwrap_or(third)
        + GAP_PX
        + reserve;
    let mut edges = SheetEdges {
        jpeg: Vec::new(),
        width: whole_width,
        height,
        located_by,
        whole_scale,
        close_up_scale,
        outline,
        strips,
        pieces,
        outside_px,
        outline_whole,
        corner_scale,
        corners,
        past_frame,
    };
    edges.jpeg = drawn(&frame, &edges, whole_height)?;
    Ok(Some(edges))
}

/// The image itself.
fn drawn(frame: &RgbImage, edges: &SheetEdges, whole_height: u32) -> Result<Vec<u8>, ComposeError> {
    let mut image = RgbImage::from_pixel(edges.width, edges.height, BAND);
    let whole = if (edges.width, whole_height) == frame.dimensions() {
        frame.clone()
    } else {
        image::imageops::resize(frame, edges.width, whole_height, FilterType::Triangle)
    };
    let (whole, label) = if edges.outline_whole {
        (
            dimmed_outside(whole, edges),
            "1 THE WHOLE FRAME, dimmed beyond the sheet and its clips: only the sheet and clips count",
        )
    } else {
        (
            whole,
            "1 THE WHOLE FRAME, nothing dimmed: sheet a part could sit on is hidden",
        )
    };
    image::imageops::replace(&mut image, &whole, 0, i64::from(BAND_HEIGHT));
    draw_text(&mut image, TEXT, 8, 7, 18.0, label);
    let second = BAND_HEIGHT + whole_height;
    draw_text(
        &mut image,
        TEXT,
        8,
        signed(second + 7),
        18.0,
        "2 CLOSE-UP x2 of the sheet's edges and clips: each edge unrolled, outside up, sheet down",
    );
    for piece in &edges.pieces {
        let [x, y, w, h] = piece.rect;
        let strip = &edges.strips[piece.strip];
        let label = if piece.from_px == 0 {
            format!("{} edge", strip.name)
        } else {
            format!("{} edge, cont.", strip.name)
        };
        draw_text(
            &mut image,
            TEXT,
            signed(x + 2),
            signed(y - ROW_LABEL_HEIGHT + 3),
            15.0,
            &label,
        );
        draw_filled_rect_mut(
            &mut image,
            Rect::at(signed(x), signed(y)).of_size(w, h),
            OFF_FRAME,
        );
        for v in 0..h {
            for u in 0..w {
                if let Some(point) = edges.source_point([x + u, y + v])
                    && let Some(colour) = sampled(frame, point)
                {
                    image.put_pixel(x + u, y + v, colour);
                }
            }
        }
    }
    draw_corners(&mut image, frame, edges);
    if let Some(line) = edges.past_frame_line() {
        draw_text(
            &mut image,
            TEXT,
            8,
            signed(edges.height - BAND_HEIGHT + 7),
            18.0,
            &line,
        );
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, QUALITY)
        .encode_image(&image)
        .map_err(|error| ComposeError::Encode {
            detail: error.to_string(),
        })?;
    Ok(jpeg)
}

/// Panel 3: its label, and each corner's view of the frame.
fn draw_corners(image: &mut RgbImage, frame: &RgbImage, edges: &SheetEdges) {
    if let Some(first) = edges.corners.first() {
        // What a strand there looks like, and what does not, is written on
        // the panel itself: a start request hands the agent this image alone,
        // and an agent shown the pale strand at the right corner took it for
        // the sheet's logo washed out by glare, and one told the logo, holes and
        // glare make no such band still took it for a printed marking.
        let label = format!(
            "3 CORNERS x{}, by the clips: a band along the rim, even pale or grainy, is a strand; print is crisp marks",
            magnification_label(edges.corner_scale / edges.whole_scale)
        );
        let band = first.rect[1] - ROW_LABEL_HEIGHT - BAND_HEIGHT;
        draw_text(image, TEXT, 8, signed(band + 7), 18.0, &label);
    }
    for view in &edges.corners {
        let [x, y, w, h] = view.rect;
        draw_text(
            image,
            TEXT,
            signed(x + 2),
            signed(y - ROW_LABEL_HEIGHT + 3),
            15.0,
            &format!("{} corner", view.name),
        );
        draw_filled_rect_mut(
            image,
            Rect::at(signed(x), signed(y)).of_size(w, h),
            OFF_FRAME,
        );
        for v in 0..h {
            for u in 0..w {
                if let Some(point) = edges.corner_source_point([x + u, y + v])
                    && let Some(colour) = sampled(frame, point)
                {
                    image.put_pixel(x + u, y + v, colour);
                }
            }
        }
    }
}

/// A magnification as its label writes it: whole, or to one decimal.
fn magnification_label(times: f64) -> String {
    let tenths = (times * 10.0).round() / 10.0;
    if (tenths - tenths.round()).abs() < 1e-9 {
        format!("{}", pixels(tenths))
    } else {
        format!("{tenths:.1}")
    }
}

/// Each of the outline's four corners the frame shows in a view of its own, in
/// one row from `top`, left to right: the view cut around the corner at `scale`
/// image pixels per frame pixel, reaching from the corner into the sheet, with
/// `reserve` pixels left under the row. A
/// corner on the frame's border is where the sheet runs out of the frame rather
/// than one of its corners, and has no view: an agent shown such a view, cut
/// off by the frame, took it for sheet hidden and held a start over a clear bed.
fn corner_views(
    outline: &[[f64; 2]],
    size: [u32; 2],
    per_width: f64,
    scale: f64,
    [top, reserve]: [u32; 2],
) -> Vec<CornerView> {
    let margin = BORDER_PX * per_width;
    let count = f64::from(u32::try_from(outline.len()).unwrap_or(u32::MAX)).max(1.0);
    let middle = outline.iter().fold([0.0, 0.0], |sum, point| {
        [sum[0] + point[0] / count, sum[1] + point[1] / count]
    });
    let every = corners(outline).map(|at| outline[at]);
    let mut found: Vec<[f64; 2]> = every
        .into_iter()
        .filter(|corner| {
            corner[0] >= margin
                && corner[1] >= margin
                && corner[0] <= f64::from(size[0]) - margin
                && corner[1] <= f64::from(size[1]) - margin
        })
        .collect();
    // A sheet running out of the frame at every corner still has its corners'
    // views, so panel 3, which the image's line names, is never empty.
    if found.is_empty() {
        found = every.to_vec();
    }
    // Left to right, as they lie in the frame.
    found.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let shown = u32::try_from(found.len()).unwrap_or(1).max(1);
    let width = ((WHOLE_FRAME_WIDTH - (shown - 1) * GAP_PX) / shown).min(CORNER_VIEW_WIDTH);
    let height = SHOWN_UNSCALED_HEIGHT
        .saturating_sub(top + ROW_LABEL_HEIGHT + GAP_PX + reserve)
        .clamp(CORNER_VIEW_HEIGHTS[0], CORNER_VIEW_HEIGHTS[1]);
    let span = [f64::from(width) / scale, f64::from(height) / scale];
    found
        .iter()
        .enumerate()
        .map(|(index, &corner)| {
            let away = [corner[0] - middle[0], corner[1] - middle[1]];
            let length = away[0].hypot(away[1]).max(1e-9);
            // The view's centre lies inward of the corner along the way it
            // points, so a corner pointing straight out of one side sits
            // [`CORNER_AT`] in from that side, centred along it, and one
            // pointing out of two sides sits nearer the middle of both.
            let origin = [0, 1].map(|axis| {
                let centre = corner[axis] - (0.5 - CORNER_AT) * span[axis] * away[axis] / length;
                centre - span[axis] / 2.0
            });
            let column = u32::try_from(index).unwrap_or(0);
            CornerView {
                name: facing(&[[away[0], away[1]]]),
                corner,
                origin,
                rect: [
                    column * (width + GAP_PX),
                    top + ROW_LABEL_HEIGHT,
                    width,
                    height,
                ],
            }
        })
        .collect()
}

/// How many times longer than it is wide the smallest rectangle enclosing a
/// convex outline is, that rectangle having a side along one of its edges.
fn aspect(outline: &[[f64; 2]]) -> f64 {
    let mut smallest: Option<(f64, f64, f64)> = None;
    for (index, &from) in outline.iter().enumerate() {
        let to = outline[(index + 1) % outline.len()];
        let length = (to[0] - from[0]).hypot(to[1] - from[1]);
        if length <= f64::EPSILON {
            continue;
        }
        let along = [(to[0] - from[0]) / length, (to[1] - from[1]) / length];
        let (mut low, mut high, mut across) = (f64::INFINITY, f64::NEG_INFINITY, 0.0_f64);
        for point in outline {
            let offset = [point[0] - from[0], point[1] - from[1]];
            let reach = offset[0].mul_add(along[0], offset[1] * along[1]);
            low = low.min(reach);
            high = high.max(reach);
            across = across.max(offset[1].mul_add(along[0], -offset[0] * along[1]).abs());
        }
        let extent = high - low;
        if smallest.is_none_or(|(area, _, _)| extent * across < area) {
            smallest = Some((extent * across, extent, across));
        }
    }
    smallest.map_or(f64::INFINITY, |(_, extent, across)| {
        extent.max(across) / extent.min(across).max(f64::EPSILON)
    })
}

/// Whether every edge shows the sheet: over at least [`STEP_SHOWN_FROM`] of
/// each strip's samples, the band just inside it is [`STEP_GREY`] lighter than
/// the band just beyond.
fn shows_every_edge(frame: &RgbImage, strips: &[EdgeStrip], per_width: f64) -> bool {
    let band = |point: [f64; 2], normal: [f64; 2], sign: f64| {
        let (mut total, mut count) = (0.0, 0.0);
        let mut reach = STEP_BAND_PX[0];
        while reach <= STEP_BAND_PX[1] {
            let at = [
                point[0] + sign * normal[0] * reach * per_width,
                point[1] + sign * normal[1] * reach * per_width,
            ];
            if let Some(Rgb([red, green, blue])) = sampled(frame, at) {
                total += f64::from(red).mul_add(
                    0.299,
                    f64::from(green).mul_add(0.587, f64::from(blue) * 0.114),
                );
                count += 1.0;
            }
            reach += 2.0;
        }
        (count > 0.0).then(|| total / count)
    };
    strips.iter().all(|strip| {
        let (mut read, mut shown) = (0_u32, 0_u32);
        for (point, normal) in strip.points.iter().zip(&strip.normals).step_by(STEP_EVERY) {
            if let (Some(sheet), Some(beyond)) =
                (band(*point, *normal, -1.0), band(*point, *normal, 1.0))
            {
                read += 1;
                if sheet > beyond + STEP_GREY {
                    shown += 1;
                }
            }
        }
        read > 0 && f64::from(shown) >= STEP_SHOWN_FROM * f64::from(read)
    })
}

/// Panel 1 with every pixel farther outside the sheet's outline than its clips
/// stand dimmed to [`DIMMED`]; the sheet, its edges and the clips' band left as
/// the frame shows them.
fn dimmed_outside(mut whole: RgbImage, edges: &SheetEdges) -> RgbImage {
    for (u, v, pixel) in whole.enumerate_pixels_mut() {
        let point = [
            (f64::from(u) + 0.5) / edges.whole_scale,
            (f64::from(v) + 0.5) / edges.whole_scale,
        ];
        if edges.outside_the_clips(point) {
            for channel in &mut pixel.0 {
                *channel = channel_of(f64::from(*channel) * DIMMED);
            }
        }
    }
    whole
}

/// How far outside a convex outline, clockwise on the screen, a point lies:
/// nothing for a point on or inside it.
fn beyond(outline: &[[f64; 2]], point: [f64; 2]) -> f64 {
    let mut inside = true;
    let mut nearest = f64::INFINITY;
    for (index, &from) in outline.iter().enumerate() {
        let to = outline[(index + 1) % outline.len()];
        let edge = [to[0] - from[0], to[1] - from[1]];
        let offset = [point[0] - from[0], point[1] - from[1]];
        // Clockwise on the screen, with y down, the inside is on each edge's
        // right: a negative cross product puts the point on its left, outside.
        if edge[0] * offset[1] - edge[1] * offset[0] < 0.0 {
            inside = false;
        }
        let length = edge[0].mul_add(edge[0], edge[1] * edge[1]);
        let t = if length > 0.0 {
            (offset[0].mul_add(edge[0], offset[1] * edge[1]) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        nearest = nearest.min((offset[0] - t * edge[0]).hypot(offset[1] - t * edge[1]));
    }
    if inside { 0.0 } else { nearest }
}

/// Where each strip's pieces go: row after row of the image's width, a strip
/// begun only where its label has room, and continued in the next row.
fn laid_out(
    strips: &[EdgeStrip],
    scale: f64,
    width: u32,
    top: u32,
    strip_height: u32,
) -> Vec<Piece> {
    let row_height = ROW_LABEL_HEIGHT + strip_height + GAP_PX;
    let mut pieces = Vec::new();
    let (mut row, mut x) = (0_u32, 0_u32);
    for (index, strip) in strips.iter().enumerate() {
        let length =
            pixels(f64::from(u32::try_from(strip.points.len()).unwrap_or(u32::MAX)) * scale);
        let mut from = 0;
        while from < length {
            if width.saturating_sub(x) < MIN_PIECE_PX.min(length - from) {
                row += 1;
                x = 0;
            }
            let taken = (width - x).min(length - from);
            pieces.push(Piece {
                strip: index,
                from_px: from,
                rect: [
                    x,
                    top + row * row_height + ROW_LABEL_HEIGHT,
                    taken,
                    strip_height,
                ],
            });
            from += taken;
            x += taken + GAP_PX;
        }
    }
    pieces
}

/// The point `outward` frame pixels outward of the strip's edge, `along` frame
/// pixels along it.
fn strip_point(strip: &EdgeStrip, along: f64, outward: f64) -> [f64; 2] {
    let last = strip.points.len().saturating_sub(1);
    let clamped = along.clamp(0.0, f64::from(u32::try_from(last).unwrap_or(0)));
    let index = index_of(clamped).min(last);
    let next = (index + 1).min(last);
    let t = clamped - f64::from(u32::try_from(index).unwrap_or(0));
    let mix = |a: [f64; 2], b: [f64; 2]| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    let point = mix(strip.points[index], strip.points[next]);
    let normal = mix(strip.normals[index], strip.normals[next]);
    let length = normal[0].hypot(normal[1]).max(1e-9);
    [
        point[0] + outward * normal[0] / length,
        point[1] + outward * normal[1] / length,
    ]
}

/// The frame's colour at a point, bilinearly; nothing outside it.
fn sampled(frame: &RgbImage, [x, y]: [f64; 2]) -> Option<Rgb<u8>> {
    let (width, height) = (f64::from(frame.width()), f64::from(frame.height()));
    if !(0.0..=width - 1.0).contains(&x) || !(0.0..=height - 1.0).contains(&y) {
        return None;
    }
    let (x0, y0) = (index_of(x.floor()), index_of(y.floor()));
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let last = |size: u32| usize::try_from(size - 1).unwrap_or(0);
    let (x1, y1) = (
        (x0 + 1).min(last(frame.width())),
        (y0 + 1).min(last(frame.height())),
    );
    let at = |x: usize, y: usize| {
        frame.get_pixel(u32::try_from(x).unwrap_or(0), u32::try_from(y).unwrap_or(0))
    };
    let mut out = [0_u8; 3];
    for (channel, value) in out.iter_mut().enumerate() {
        let top = f64::from(at(x0, y0)[channel]) * (1.0 - fx) + f64::from(at(x1, y0)[channel]) * fx;
        let bottom =
            f64::from(at(x0, y1)[channel]) * (1.0 - fx) + f64::from(at(x1, y1)[channel]) * fx;
        *value = channel_of(top * (1.0 - fy) + bottom * fy);
    }
    Some(Rgb(out))
}

/// The sheet's region in the frame itself, as the points of its outline in
/// frame pixels: the largest smooth, lit region of a working copy, weighed by
/// its area and the square of its mean grey. Nothing when no region is large,
/// lit and convex enough to be a sheet.
fn outline_in_frame(frame: &RgbImage) -> Option<Vec<[f64; 2]>> {
    let scale = f64::from(frame.width()) / f64::from(WORK_WIDTH);
    let work_height = pixels(f64::from(frame.height()) / scale).max(1);
    let work = image::imageops::grayscale(&image::imageops::resize(
        frame,
        WORK_WIDTH,
        work_height,
        FilterType::Triangle,
    ));
    let (width, height) = (
        usize::try_from(WORK_WIDTH).ok()?,
        usize::try_from(work.height()).ok()?,
    );
    let raw: Vec<f64> = work
        .as_raw()
        .iter()
        .map(|value| f64::from(*value))
        .collect();
    let grey = blurred(&raw, width, height, WORK_BLUR_SIGMA);
    let at = |x: usize, y: usize| grey[y * width + x];
    let smooth: Vec<bool> = (0..width * height)
        .map(|k| {
            let (x, y) = (k % width, k / width);
            let (left, right) = (x.saturating_sub(1), (x + 1).min(width - 1));
            let (up, down) = (y.saturating_sub(1), (y + 1).min(height - 1));
            let gx = ((at(right, up) - at(left, up))
                + 2.0 * (at(right, y) - at(left, y))
                + (at(right, down) - at(left, down)))
                / 8.0;
            let gy = ((at(left, down) - at(left, up))
                + 2.0 * (at(x, down) - at(x, up))
                + (at(right, down) - at(right, up)))
                / 8.0;
            gx.hypot(gy) < SMOOTH_BELOW
        })
        .collect();
    let (labels, regions) = regions_of(&smooth, &grey, width, height);
    let total = f64::from(u32::try_from(width * height).ok()?);
    let (label, region) = regions
        .iter()
        .enumerate()
        .filter(|(_, region)| region.share(total) >= MIN_SHARE && region.mean() >= LIT_FROM)
        .max_by(|a, b| a.1.weight().total_cmp(&b.1.weight()))?;
    let centres: Vec<[f64; 2]> = labels
        .iter()
        .enumerate()
        .filter(|(_, of)| **of == label)
        .map(|(k, _)| [coordinate(k % width) + 0.5, coordinate(k / width) + 0.5])
        .collect();
    let hull = convex_hull(&centres);
    if region.area / polygon_area(&hull).abs().max(1.0) < MIN_FILL {
        return None;
    }
    Some(hull.iter().map(|[x, y]| [x * scale, y * scale]).collect())
}

/// One connected smooth region of the working copy.
#[derive(Debug, Clone, Copy, Default)]
struct Region {
    /// Its pixels.
    area: f64,
    /// The sum of their grey.
    grey: f64,
}

impl Region {
    /// Its mean grey.
    fn mean(self) -> f64 {
        self.grey / self.area.max(1.0)
    }

    /// Its share of `total` pixels.
    fn share(self, total: f64) -> f64 {
        self.area / total
    }

    /// What the sheet is chosen by: its area, weighed by the square of its
    /// mean grey, so a large dim wall loses to a lit sheet.
    fn weight(self) -> f64 {
        self.area * self.mean() * self.mean()
    }
}

/// The four-connected regions of the `smooth` pixels: each pixel's region, and
/// each region.
fn regions_of(
    smooth: &[bool],
    grey: &[f64],
    width: usize,
    height: usize,
) -> (Vec<usize>, Vec<Region>) {
    let mut labels = vec![usize::MAX; smooth.len()];
    let mut regions = Vec::new();
    for start in 0..smooth.len() {
        if !smooth[start] || labels[start] != usize::MAX {
            continue;
        }
        let label = regions.len();
        let mut region = Region::default();
        let mut stack = vec![start];
        labels[start] = label;
        while let Some(at) = stack.pop() {
            region.area += 1.0;
            region.grey += grey[at];
            let (x, y) = (at % width, at / width);
            let neighbours = [
                (x > 0).then(|| at - 1),
                (x + 1 < width).then(|| at + 1),
                (y > 0).then(|| at - width),
                (y + 1 < height).then(|| at + width),
            ];
            for next in neighbours.into_iter().flatten() {
                if smooth[next] && labels[next] == usize::MAX {
                    labels[next] = label;
                    stack.push(next);
                }
            }
        }
        regions.push(region);
    }
    (labels, regions)
}

/// The convex hull of a set of points, by the monotone chain.
fn convex_hull(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    sorted.dedup();
    if sorted.len() < 3 {
        return sorted;
    }
    let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut hull: Vec<[f64; 2]> = Vec::with_capacity(sorted.len() * 2);
    for pass in [sorted.clone(), sorted.iter().rev().copied().collect()] {
        let floor = hull.len();
        for point in pass {
            while hull.len() >= floor + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], point) <= 0.0
            {
                hull.pop();
            }
            hull.push(point);
        }
        hull.pop();
    }
    hull
}

/// The polygon's signed area by the shoelace formula, positive
/// for a polygon running clockwise on the screen, where `y` grows downward.
fn polygon_area(polygon: &[[f64; 2]]) -> f64 {
    let n = polygon.len();
    (0..n)
        .map(|i| {
            let (a, b) = (polygon[i], polygon[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// The polygon running clockwise on the screen, so the outward normal of an
/// edge running along `t` is `(t.y, -t.x)`.
fn clockwise(mut polygon: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    if polygon_area(&polygon) < 0.0 {
        polygon.reverse();
    }
    polygon
}

/// The indices of the hull's four corners, in order: the four of its vertices
/// spanning the largest quadrilateral, chosen among the vertices that turn it
/// most.
fn corners(hull: &[[f64; 2]]) -> [usize; 4] {
    let mut kept: Vec<usize> = (0..hull.len()).collect();
    // The vertex whose removal changes the outline least goes first.
    while kept.len() > MAX_CORNER_CANDIDATES {
        let n = kept.len();
        let least = (0..n)
            .min_by(|&a, &b| {
                let area = |i: usize| {
                    polygon_area(&[
                        hull[kept[(i + n - 1) % n]],
                        hull[kept[i]],
                        hull[kept[(i + 1) % n]],
                    ])
                    .abs()
                };
                area(a).total_cmp(&area(b))
            })
            .unwrap_or(0);
        kept.remove(least);
    }
    let n = kept.len();
    let mut best = ([0, 1, 2, 3], f64::MIN);
    for a in 0..n {
        for b in a + 1..n {
            for c in b + 1..n {
                for d in c + 1..n {
                    let area =
                        polygon_area(&[hull[kept[a]], hull[kept[b]], hull[kept[c]], hull[kept[d]]]);
                    if area > best.1 {
                        best = ([kept[a], kept[b], kept[c], kept[d]], area);
                    }
                }
            }
        }
    }
    best.0
}

/// Every edge of the outline shown, a strip each: the hull between two corners
/// resampled a pixel apart and carried past each corner by the strip's reach
/// outside, the runs of it lying inside the frame's border, each long enough.
fn strips_of(outline: &[[f64; 2]], size: [u32; 2], per_width: f64) -> Vec<EdgeStrip> {
    let corners = corners(outline);
    let n = outline.len();
    let margin = BORDER_PX * per_width;
    let (width, height) = (f64::from(size[0]), f64::from(size[1]));
    let inside = |[x, y]: [f64; 2]| {
        x >= margin && y >= margin && x <= width - margin && y <= height - margin
    };
    let mut strips = Vec::new();
    for side in 0..4 {
        let (from, to) = (corners[side], corners[(side + 1) % 4]);
        let mut chain = vec![outline[from]];
        let mut at = from;
        while at != to {
            at = (at + 1) % n;
            chain.push(outline[at]);
        }
        let points = extended(&resampled(&chain), OUTSIDE_PX * per_width);
        let normals = normals_of(&points);
        let mut run: Vec<usize> = Vec::new();
        for index in 0..=points.len() {
            if index < points.len() && inside(points[index]) {
                run.push(index);
                continue;
            }
            if f64::from(u32::try_from(run.len()).unwrap_or(0)) >= MIN_RUN_PX * per_width {
                let (points, normals): (Vec<_>, Vec<_>) =
                    run.iter().map(|&k| (points[k], normals[k])).unzip();
                let name = facing(&normals);
                strips.push(EdgeStrip {
                    name,
                    points,
                    normals,
                });
            }
            run.clear();
        }
    }
    strips
}

/// A polyline resampled at one pixel along its length.
fn resampled(chain: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut out = vec![chain[0]];
    let mut carried = 0.0;
    for pair in chain.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let length = (b[0] - a[0]).hypot(b[1] - a[1]);
        let mut t = 1.0 - carried;
        while t <= length {
            let f = t / length;
            out.push([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]);
            t += 1.0;
        }
        carried = length - (t - 1.0);
    }
    out
}

/// A resampled polyline carried `reach` pixels on past each end, along its end
/// direction, so a corner and what stands at it are in both its strips.
fn extended(points: &[[f64; 2]], reach: f64) -> Vec<[f64; 2]> {
    if points.len() < 2 {
        return points.to_vec();
    }
    let unit = |a: [f64; 2], b: [f64; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = dx.hypot(dy).max(1e-9);
        [dx / length, dy / length]
    };
    let steps = index_of(reach.round());
    let reach_back = TANGENT_REACH.min(points.len() - 1);
    let first = points[0];
    let back = unit(points[reach_back], first);
    let last = points[points.len() - 1];
    let on = unit(points[points.len() - 1 - reach_back], last);
    let mut out: Vec<[f64; 2]> = (1..=steps)
        .rev()
        .map(|k| {
            let k = coordinate(k);
            [first[0] + back[0] * k, first[1] + back[1] * k]
        })
        .collect();
    out.extend_from_slice(points);
    out.extend((1..=steps).map(|k| {
        let k = coordinate(k);
        [last[0] + on[0] * k, last[1] + on[1] * k]
    }));
    out
}

/// The outward normal at each point of a polyline running clockwise on the
/// screen, read over [`TANGENT_REACH`] samples either side.
fn normals_of(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let last = points.len().saturating_sub(1);
    (0..points.len())
        .map(|k| {
            let (a, b) = (
                points[k.saturating_sub(TANGENT_REACH)],
                points[(k + TANGENT_REACH).min(last)],
            );
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let length = dx.hypot(dy).max(1e-9);
            [dy / length, -dx / length]
        })
        .collect()
}

/// Which way an edge with these outward normals faces in the frame.
fn facing(normals: &[[f64; 2]]) -> &'static str {
    let sum = normals
        .iter()
        .fold([0.0, 0.0], |sum, n| [sum[0] + n[0], sum[1] + n[1]]);
    // Up the screen is a positive angle.
    let degrees = (-sum[1]).atan2(sum[0]).to_degrees();
    let names = [
        "right",
        "upper-right",
        "top",
        "upper-left",
        "left",
        "lower-left",
        "bottom",
        "lower-right",
    ];
    let sector = ((degrees + 360.0 + 22.5) / 45.0).floor();
    names[index_of(sector) % names.len()]
}

/// A non-negative whole number of pixels, rounded.
fn pixels(value: f64) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the range of a pixel count just above"
    )]
    let count = value.round().clamp(0.0, f64::from(u32::MAX)) as u32;
    count
}

/// A non-negative whole number as an index, rounded down.
fn index_of(value: f64) -> usize {
    usize::try_from(pixels(value.floor())).unwrap_or(0)
}

/// An index as a coordinate.
fn coordinate(index: usize) -> f64 {
    f64::from(u32::try_from(index).unwrap_or(u32::MAX))
}

/// A colour channel, rounded and clamped.
fn channel_of(value: f64) -> u8 {
    u8::try_from(pixels(value).min(255)).unwrap_or(u8::MAX)
}

/// A pixel position as a drawing coordinate.
fn signed(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

#[cfg(test)]
mod tests {
    use super::{aspect, beyond, clockwise, convex_hull, corners, facing, polygon_area, resampled};

    #[test]
    fn a_square_hull_runs_clockwise_on_the_screen_with_its_four_corners() {
        let mut points = vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
            [5.0, 5.0],
        ];
        for k in 1..10 {
            points.push([f64::from(k), 0.0]);
        }
        let hull = clockwise(convex_hull(&points));
        assert_eq!(hull.len(), 4, "{hull:?}");
        assert!(polygon_area(&hull) > 0.0);
        let mut found = corners(&hull).to_vec();
        found.sort_unstable();
        assert_eq!(found, vec![0, 1, 2, 3]);
    }

    #[test]
    fn an_outline_is_as_long_over_its_width_as_its_smallest_enclosing_rectangle() {
        let square = clockwise(convex_hull(&[
            [0.0, 0.0],
            [0.0, 10.0],
            [10.0, 10.0],
            [10.0, 0.0],
        ]));
        assert!((aspect(&square) - 1.0).abs() < 1e-9);
        let band = clockwise(convex_hull(&[
            [0.0, 0.0],
            [0.0, 10.0],
            [30.0, 10.0],
            [30.0, 0.0],
        ]));
        assert!((aspect(&band) - 3.0).abs() < 1e-9);
        let diagonal = clockwise(convex_hull(&[
            [0.0, 0.0],
            [30.0, 30.0],
            [35.0, 25.0],
            [5.0, -5.0],
        ]));
        assert!(
            (aspect(&diagonal) - 6.0).abs() < 1e-9,
            "{}",
            aspect(&diagonal)
        );
    }

    #[test]
    fn a_point_is_beyond_a_clockwise_outline_only_outside_it() {
        let square = clockwise(convex_hull(&[
            [0.0, 0.0],
            [0.0, 10.0],
            [10.0, 10.0],
            [10.0, 0.0],
        ]));
        assert!(beyond(&square, [5.0, 5.0]).abs() < f64::EPSILON);
        assert!(beyond(&square, [10.0, 3.0]).abs() < f64::EPSILON);
        assert!((beyond(&square, [13.0, 5.0]) - 3.0).abs() < 1e-9);
        assert!((beyond(&square, [-3.0, -4.0]) - 5.0).abs() < 1e-9);
    }

    #[test]
    fn a_polyline_is_resampled_a_pixel_apart() {
        let points = resampled(&[[0.0, 0.0], [2.5, 0.0], [2.5, 2.5]]);
        assert_eq!(points.len(), 6, "{points:?}");
        assert!((points[3][0] - 2.5).abs() < 1e-9 && (points[3][1] - 0.5).abs() < 1e-9);
    }

    #[test]
    fn an_edge_is_named_by_the_way_it_faces() {
        assert_eq!(facing(&[[0.0, -1.0]]), "top");
        assert_eq!(facing(&[[1.0, 0.0]]), "right");
        assert_eq!(facing(&[[0.7, 0.7]]), "lower-right");
        assert_eq!(facing(&[[-1.0, 0.0]]), "left");
    }
}
