//! Whether the part has left its place since the last check, measured rather
//! than judged by eye.
//!
//! A part that came loose and was pushed aside leaves its planned walls over
//! bare sheet: panel 1 draws this layer's wall where the part should stand,
//! and the camera sees only the sheet there. An eye can read that as a head
//! in the way, or as the part still in place; a turn that had just been told
//! a person resumed the print once read it as nothing new.
//!
//! What tells a part from bare sheet is an edge: a part's walls, rims and
//! faces stand out sharply against what lies beside them, while a bare
//! sheet, textured or smooth, has only its own grain. So every wall this
//! layer has sent and the head or gantry cannot be hiding
//! ([`crate::Occluders`]) is sampled every [`SAMPLE_PX`] along its projected
//! line. Each frame's own grain is the median of the strongest grey edge
//! within [`EMPTY_REACH_PX`] over a grid of the bed clear of every object's
//! footprint ([`SHEET_CLEARANCE_MM`]).
//!
//! - A sample **had the part** when the last check's frame shows an edge of
//!   at least [`PART_EDGE`] times its grain within [`PART_REACH_PX`] of it:
//!   the part stood at or beside the drawn wall then.
//! - It is **emptied** when this frame shows no edge of [`SHEET_EDGE`] times
//!   its grain within [`EMPTY_REACH_PX`], and its colour lies within
//!   [`SHEET_SPREADS`] spreads, at least [`SHEET_FLOOR`] levels and at most
//!   [`SHEET_REACH_MAX`], of the sheet nearest it: the [`NEAREST_SHEET`]
//!   grid readings closest in the frame that are themselves bare. The colour
//!   is what keeps a smooth face of the head, or a smooth dark part, from
//!   passing for sheet. Nor may it lie within [`SAME_COLOUR`] levels of what
//!   the last check's frame had there: what has not changed is still the part.
//!
//! The verdict is [`Place::moved`] only when at least [`MIN_SAMPLES`] had the
//! part and at least [`MOVED_SHARE`] of them are emptied. Over the frames
//! `tests/fixtures_suite/place.rs` holds, the jar top pushed off its walls at
//! Z 10 mm emptied 40% and 91% against the two frames before it, the jar top
//! off the sheet on its first layers 75%, the PETG cone that stayed in place
//! 15%, or 23% drawn without its camera's correction, and no part in place more
//! than 28.8%. Nor did one over every frame four recorded prints kept, each
//! against each of the three before it.
//!
//! One frame does not settle it, so a frame measured moved is followed by a
//! second against the same earlier one. A loose part the head drags about can
//! lie partly over its own place again by then, and what its second frame reads
//! moves with where the head stands: the jar top 48 seconds after it came loose
//! emptied anywhere from 20.0% to 32% over the next 20,000 bytes of its job. A
//! part in place reads the same, so no second frame says by itself that nothing
//! moved. One [`Place::in_place`] finds at most [`IN_PLACE_SHARE`] emptied in
//! reads as the part in place, and one between the two shares as neither; the
//! picture decides both. Anything else —
//! too little wall in view, a head across the walls, a sheet the measurement
//! cannot read — is no verdict either.

use image::{GrayImage, RgbImage};

use crate::geometry::{Projected, sample_along, signed_distance};
use crate::occlusion::Occluders;

/// How far apart samples lie along a projected wall, in pixels.
pub const SAMPLE_PX: f64 = 4.0;

/// How far from a sample the last check's frame is searched for the part's
/// edge, in pixels: a part's rim stands a little off its layer's drawn wall
/// where the part's top steps in or out.
pub const PART_REACH_PX: i64 = 10;

/// How far from a sample this frame is searched for any edge, and how far
/// the sheet's grain is read, in pixels: the projection's own error at a
/// part's top.
pub const EMPTY_REACH_PX: i64 = 4;

/// The grey blur the frames are read through, in pixels: wider than the
/// sheet's grain, narrower than a wall.
const BLUR_SIGMA: f32 = 1.5;

/// How many times its frame's grain an edge must be for the last check's
/// frame to have had the part there.
pub const PART_EDGE: f64 = 3.0;

/// How many times its frame's grain every edge near a sample must stay under
/// for this frame to show bare sheet there.
pub const SHEET_EDGE: f64 = 1.5;

/// How many of the frame's bare sheet readings nearest a sample its colour
/// is held against.
pub const NEAREST_SHEET: usize = 24;

/// How many of those readings' own median spreads a colour may lie from
/// their median and still be sheet.
pub const SHEET_SPREADS: f64 = 3.0;

/// The least distance from that median, in RGB levels, still within the
/// sheet: the light falls off across a sheet between its readings.
pub const SHEET_FLOOR: f64 = 30.0;

/// The most distance from that median still within the sheet, in RGB levels.
/// Where the lamp's shadow crosses the readings their spread is wide, and
/// without this bound a smooth black part in that shadow is read as sheet: on
/// the PETG cone of 24 December 2026 the spread allowed up to 132 levels.
pub const SHEET_REACH_MAX: f64 = 50.0;

/// The most a sample's colour may differ from what the last check's frame had
/// at the same pixel and still be what stood there then, in RGB levels. Over
/// the frames `tests/fixtures_suite/place.rs` holds, 10 brings the highest
/// share of a part in place from 30.9% to 28.8% and the lowest detachment only
/// from 40.4% to 40.2%, so the two stand further apart. A wider bound spares
/// samples a dark part really left: 20 brings that detachment to 36.5%.
pub const SAME_COLOUR: f64 = 10.0;

/// The fewest samples that had the part a verdict is drawn from.
pub const MIN_SAMPLES: usize = 40;

/// The least share of those that must be emptied.
pub const MOVED_SHARE: f64 = 0.35;

/// The most of those that may be emptied for a second frame to read as the part
/// in place. It does not prove one: a part that really came loose emptied as
/// little as 20.0% there, and parts in place up to 28.8%.
pub const IN_PLACE_SHARE: f64 = 0.25;

/// The bed the sheet is read over, `[[x0, x1], [y0, y1]]` in bed millimetres.
const BED_MM: [[f64; 2]; 2] = [[5.0, 245.0], [5.0, 215.0]];

/// How far apart the sheet is read, in bed millimetres.
const SHEET_STEP_MM: f64 = 6.0;

/// How far clear of every object's footprint the sheet is read, in bed
/// millimetres: clear of a brim, and of the part's own shadow.
pub const SHEET_CLEARANCE_MM: f64 = 10.0;

/// The fewest readings a frame's sheet is taken from.
const MIN_SHEET_READINGS: usize = 50;

/// Half the side of the patch a colour is the mean of, in pixels.
const HALF_PATCH: i64 = 2;

/// What the measurement found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// How many samples of sent wall in view were read in both frames.
    pub samples: usize,
    /// How many of them had the part in the last check's frame.
    pub had_part: usize,
    /// How many of those show bare sheet in this frame.
    pub emptied: usize,
}

impl Place {
    /// Whether this layer's walls lie on bare sheet where the last check's
    /// frame had the part: the part has left its place.
    #[must_use]
    pub fn moved(&self) -> bool {
        self.enough() && share(self.emptied, self.had_part) >= MOVED_SHARE
    }

    /// Whether a second frame reads as the part in place after a first measured
    /// [`moved`](Self::moved): at most [`IN_PLACE_SHARE`] of what had the part
    /// shows bare sheet.
    #[must_use]
    pub fn in_place(&self) -> bool {
        self.enough() && share(self.emptied, self.had_part) <= IN_PLACE_SHARE
    }

    /// Whether enough of the part is in view for a verdict.
    #[must_use]
    pub const fn enough(&self) -> bool {
        self.had_part >= MIN_SAMPLES
    }
}

/// What the measurement is given, every place in source pixels through the
/// print's correction.
pub(crate) struct PlaceInputs<'a> {
    /// The frame being checked.
    pub(crate) current: &'a RgbImage,
    /// The last check's frame.
    pub(crate) previous: &'a RgbImage,
    /// This layer's pieces.
    pub(crate) drawn: &'a [Projected],
    /// The job's file position: a wall is read only once sent.
    pub(crate) file_position_bytes: Option<u64>,
    /// What hides the nozzle's plane wherever the nozzle is.
    pub(crate) occluders: Option<&'a Occluders>,
    /// Where the bed clear of every object lies.
    pub(crate) sheet_px: &'a [[f64; 2]],
}

/// Measure whether the part has left its place. `None` when either frame's
/// sheet cannot be read.
pub(crate) fn measure_place(inputs: &PlaceInputs<'_>) -> Option<Place> {
    let then = Edges::of(inputs.previous);
    let now = Edges::of(inputs.current);
    let grain_then = then.grain(inputs.sheet_px)?;
    let grain_now = now.grain(inputs.sheet_px)?;
    let sheet = BareSheet::of(inputs.current, &now, inputs.sheet_px, grain_now);
    let walls: Vec<Projected> = inputs
        .drawn
        .iter()
        .filter(|piece| {
            piece.kind == printobserver_core::ExtrusionKind::Wall
                && inputs
                    .file_position_bytes
                    .is_none_or(|position| piece.ends_at <= position)
                && !inputs
                    .occluders
                    .is_some_and(|occluders| occluders.hides(piece.middle_mm))
        })
        .copied()
        .collect();
    let mut place = Place {
        samples: 0,
        had_part: 0,
        emptied: 0,
    };
    for at in sample_along(&walls, SAMPLE_PX) {
        let (Some(earlier), Some(current)) = (
            then.strongest(at, PART_REACH_PX),
            now.strongest(at, EMPTY_REACH_PX),
        ) else {
            continue;
        };
        place.samples += 1;
        if earlier < PART_EDGE * grain_then {
            continue;
        }
        place.had_part += 1;
        if current < SHEET_EDGE * grain_now
            && mean_colour(inputs.current, at).is_some_and(|colour| {
                sheet.holds(at, colour) && !unchanged(inputs.previous, at, colour)
            })
        {
            place.emptied += 1;
        }
    }
    Some(place)
}

/// Where the sheet is read: a grid over the bed, none of it within
/// [`SHEET_CLEARANCE_MM`] of any object's footprint, in bed millimetres.
pub(crate) fn sheet_points_mm(hulls: &[Vec<[f64; 2]>]) -> Vec<[f64; 2]> {
    let [[x0, x1], [y0, y1]] = BED_MM;
    let mut points = Vec::new();
    let mut x = x0;
    while x <= x1 {
        let mut y = y0;
        while y <= y1 {
            if hulls
                .iter()
                .all(|hull| signed_distance([x, y], hull) >= SHEET_CLEARANCE_MM)
            {
                points.push([x, y]);
            }
            y += SHEET_STEP_MM;
        }
        x += SHEET_STEP_MM;
    }
    points
}

/// One frame, in blurred grey, read for its edges.
struct Edges {
    /// The frame in grey, blurred by [`BLUR_SIGMA`].
    grey: GrayImage,
}

impl Edges {
    /// A frame read for its edges.
    fn of(frame: &RgbImage) -> Self {
        Self {
            grey: imageproc::filter::gaussian_blur_f32(
                &image::imageops::grayscale(frame),
                BLUR_SIGMA,
            ),
        }
    }

    /// The median of the strongest edges near the sheet's points, or none
    /// when too few lie in the frame.
    fn grain(&self, points: &[[f64; 2]]) -> Option<f64> {
        let mut readings: Vec<f64> = points
            .iter()
            .filter_map(|at| self.strongest(*at, EMPTY_REACH_PX))
            .collect();
        if readings.len() < MIN_SHEET_READINGS {
            return None;
        }
        Some(median(&mut readings))
    }

    /// The strongest Sobel gradient within `reach` of a pixel, or none when
    /// that reach would leave the frame.
    fn strongest(&self, at: [f64; 2], reach: i64) -> Option<f64> {
        let [x, y] = pixel(at)?;
        let (width, height) = (i64::from(self.grey.width()), i64::from(self.grey.height()));
        let edge = reach + 1;
        if x < edge || y < edge || x >= width - edge || y >= height - edge {
            return None;
        }
        let mut strongest = 0.0_f64;
        for row in (y - reach)..=(y + reach) {
            for column in (x - reach)..=(x + reach) {
                strongest = strongest.max(self.sobel(column, row));
            }
        }
        Some(strongest)
    }

    /// The Sobel gradient's magnitude at a pixel at least one inside the
    /// frame.
    fn sobel(&self, x: i64, y: i64) -> f64 {
        let at = |dx: i64, dy: i64| {
            let (Ok(column), Ok(row)) = (u32::try_from(x + dx), u32::try_from(y + dy)) else {
                return 0.0;
            };
            f64::from(self.grey.get_pixel(column, row).0[0])
        };
        let gx = at(1, -1) + 2.0 * at(1, 0) + at(1, 1) - at(-1, -1) - 2.0 * at(-1, 0) - at(-1, 1);
        let gy = at(-1, 1) + 2.0 * at(0, 1) + at(1, 1) - at(-1, -1) - 2.0 * at(0, -1) - at(1, -1);
        gx.hypot(gy)
    }
}

/// The bare sheet of one frame: where each grid reading with no edge stronger
/// than [`SHEET_EDGE`] times the grain lies, and its colour.
struct BareSheet {
    /// Each bare reading's pixel and mean colour.
    readings: Vec<([f64; 2], [f64; 3])>,
}

impl BareSheet {
    /// The bare readings among the sheet's points.
    fn of(frame: &RgbImage, edges: &Edges, points: &[[f64; 2]], grain: f64) -> Self {
        let readings = points
            .iter()
            .filter(|at| {
                edges
                    .strongest(**at, EMPTY_REACH_PX)
                    .is_some_and(|edge| edge < SHEET_EDGE * grain)
            })
            .filter_map(|at| mean_colour(frame, *at).map(|colour| (*at, colour)))
            .collect();
        Self { readings }
    }

    /// Whether a colour at a pixel is the colour of the sheet nearest it.
    fn holds(&self, at: [f64; 2], colour: [f64; 3]) -> bool {
        if self.readings.len() < NEAREST_SHEET {
            return false;
        }
        let mut nearest: Vec<(f64, [f64; 3])> = self
            .readings
            .iter()
            .map(|(place, colour)| ((place[0] - at[0]).hypot(place[1] - at[1]), *colour))
            .collect();
        nearest.sort_by(|a, b| a.0.total_cmp(&b.0));
        nearest.truncate(NEAREST_SHEET);
        let centre = [0, 1, 2].map(|channel| {
            let mut values: Vec<f64> = nearest.iter().map(|(_, colour)| colour[channel]).collect();
            median(&mut values)
        });
        let mut spreads: Vec<f64> = nearest
            .iter()
            .map(|(_, colour)| distance(*colour, centre))
            .collect();
        let reach = (SHEET_SPREADS * median(&mut spreads)).clamp(SHEET_FLOOR, SHEET_REACH_MAX);
        distance(colour, centre) <= reach
    }
}

/// A finite pixel, rounded.
fn pixel(at: [f64; 2]) -> Option<[i64; 2]> {
    if !(at[0].is_finite() && at[1].is_finite()) || at[0].abs() > 1e6 || at[1].abs() > 1e6 {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a finite pixel coordinate within a million of the frame, so it fits"
    )]
    Some([at[0].round() as i64, at[1].round() as i64])
}

/// The mean colour of the patch centred on a pixel, or none when it would
/// leave the frame.
fn mean_colour(frame: &RgbImage, at: [f64; 2]) -> Option<[f64; 3]> {
    let [x, y] = pixel(at)?;
    let (width, height) = (i64::from(frame.width()), i64::from(frame.height()));
    if x < HALF_PATCH || y < HALF_PATCH || x >= width - HALF_PATCH || y >= height - HALF_PATCH {
        return None;
    }
    let mut sum = [0.0; 3];
    let mut count = 0.0;
    for row in (y - HALF_PATCH)..=(y + HALF_PATCH) {
        for column in (x - HALF_PATCH)..=(x + HALF_PATCH) {
            let (Ok(column), Ok(row)) = (u32::try_from(column), u32::try_from(row)) else {
                return None;
            };
            let pixel = frame.get_pixel(column, row).0;
            for (total, value) in sum.iter_mut().zip(pixel) {
                *total += f64::from(value);
            }
            count += 1.0;
        }
    }
    Some(sum.map(|total| total / count))
}

/// Whether a colour at a pixel is the one the last check's frame had there, so
/// what it shows is what stood there then.
fn unchanged(previous: &RgbImage, at: [f64; 2], colour: [f64; 3]) -> bool {
    mean_colour(previous, at).is_some_and(|before| distance(before, colour) <= SAME_COLOUR)
}

/// The distance between two colours, in RGB levels.
fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The median of values, which it sorts.
fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// One count over another, as a share; nothing of nothing is no share.
fn share(count: usize, of: usize) -> f64 {
    let exact = |count: usize| f64::from(u32::try_from(count).unwrap_or(u32::MAX));
    if of == 0 {
        0.0
    } else {
        exact(count) / exact(of)
    }
}
