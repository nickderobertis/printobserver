//! How much of the sheet runs past the frame: measured, so that whether sheet
//! a part could sit on is out of view is a figure rather than a guess.
//!
//! The located outline is the sheet's region as the frame shows it, so where
//! the sheet runs past the frame its outline runs along the frame's border. The
//! two edges meeting that border are carried on past it until they meet, which
//! is where the sheet's corner lies; the part between the border and that
//! corner is the sheet the frame does not show. It is put in millimetres by the
//! map that takes the sheet's four corners, so placed, to the sheet's own size.
//! A raised bed's far corner past the top of the frame is a few centimetres
//! along each edge, which an agent left to judge it by eye once took for sheet
//! that could hide a part, and held a start over a clear bed.

use nalgebra::{SMatrix, SVector};

use super::{BORDER_PX, clockwise, convex_hull, corners, facing, polygon_area};

/// The sheet's size in millimetres: the CORE One's two PEI sheets' committed
/// outlines measure 253 to 255 by 241 to 243 mm, near enough square that which
/// pair of edges is the longer moves a figure by under five per cent.
const SHEET_MM: [f64; 2] = [254.0, 242.0];

/// How far back along the outline from the border each edge's direction is
/// read, in pixels of a frame
/// [`WHOLE_FRAME_WIDTH`](crate::whole_frame::WHOLE_FRAME_WIDTH) wide: past the outline's
/// working-resolution steps, short of the next corner.
const REACH_PX: f64 = 100.0;

/// One stretch of sheet past the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PastFrame {
    /// Which way the hidden corner points from the sheet's middle.
    pub name: &'static str,
    /// Where the hidden corner lies, in frame pixels, outside the frame.
    pub corner: [f64; 2],
    /// How far along each of its two edges the sheet is out of view, in
    /// millimetres.
    pub legs_mm: [f64; 2],
    /// Its share of the sheet's area.
    pub share: f64,
}

impl PastFrame {
    /// What the image says of it.
    #[must_use]
    pub fn said(&self) -> String {
        let percent = self.share * 100.0;
        let share = if percent < 0.5 {
            "under 1%".to_owned()
        } else {
            format!("{percent:.0}%")
        };
        format!(
            "{} corner, about {:.0} x {:.0} mm along its edges, {share} of the sheet",
            self.name, self.legs_mm[0], self.legs_mm[1]
        )
    }
}

/// Every stretch of the sheet past the frame whose two edges meet beyond it:
/// none for an outline the frame holds whole.
pub(super) fn past_frame(outline: &[[f64; 2]], size: [u32; 2], per_width: f64) -> Vec<PastFrame> {
    let margin = BORDER_PX * per_width;
    let (width, height) = (f64::from(size[0]), f64::from(size[1]));
    let on_border =
        |[x, y]: [f64; 2]| x < margin || y < margin || x > width - margin || y > height - margin;
    let n = outline.len();
    let Some(start) = (0..n).find(|&k| !on_border(outline[k])) else {
        return Vec::new();
    };
    let hull: Vec<[f64; 2]> = (0..n).map(|k| outline[(start + k) % n]).collect();
    let reach = REACH_PX * per_width;
    let mut runs = Vec::new();
    let mut k = 0;
    while k < n {
        if !on_border(hull[k]) {
            k += 1;
            continue;
        }
        let first = k;
        while k + 1 < n && on_border(hull[k + 1]) {
            k += 1;
        }
        runs.push((first, k));
        k += 1;
    }
    let tips: Vec<([f64; 2], usize, usize)> = runs
        .into_iter()
        .filter_map(|(first, last)| {
            let before = along(&hull, first, reach, false, &on_border)?;
            let after = along(&hull, last, reach, true, &on_border)?;
            let tip = meeting(before, hull[first], after, hull[last])?;
            let inside = tip[0] >= 0.0 && tip[1] >= 0.0 && tip[0] <= width && tip[1] <= height;
            let far = (width * width + height * height).sqrt();
            let near = (tip[0] - hull[first][0]).hypot(tip[1] - hull[first][1]) <= far;
            (!inside && near).then_some((tip, first, last))
        })
        .collect();
    if tips.is_empty() {
        return Vec::new();
    }
    let mut whole: Vec<[f64; 2]> = hull.clone();
    whole.extend(tips.iter().map(|(tip, _, _)| *tip));
    let whole = clockwise(convex_hull(&whole));
    if whole.len() < 4 {
        return Vec::new();
    }
    let found = corners(&whole).map(|at| whole[at]);
    let Some(to_mm) = mapping(found) else {
        return Vec::new();
    };
    let count = f64::from(u32::try_from(found.len()).unwrap_or(4));
    let middle = found.iter().fold([0.0, 0.0], |sum, point| {
        [sum[0] + point[0] / count, sum[1] + point[1] / count]
    });
    tips.into_iter()
        .filter_map(|(tip, first, last)| {
            let hidden: Vec<[f64; 2]> = std::iter::once(tip)
                .chain((first..=last).map(|k| hull[k]))
                .map(&to_mm)
                .collect();
            let corner = to_mm(tip);
            let leg = |point: [f64; 2]| (point[0] - corner[0]).hypot(point[1] - corner[1]);
            let legs_mm = [leg(to_mm(hull[first])), leg(to_mm(hull[last]))];
            let share = polygon_area(&hidden).abs() / (SHEET_MM[0] * SHEET_MM[1]);
            (legs_mm.iter().all(|leg| leg.is_finite()) && share.is_finite()).then(|| PastFrame {
                name: facing(&[[tip[0] - middle[0], tip[1] - middle[1]]]),
                corner: tip,
                legs_mm,
                share,
            })
        })
        .collect()
}

/// The point at least `reach` pixels along the outline from `from`, forward or
/// back, short of the border: the far end of the edge meeting the border there.
fn along(
    hull: &[[f64; 2]],
    from: usize,
    reach: f64,
    forward: bool,
    on_border: &impl Fn([f64; 2]) -> bool,
) -> Option<[f64; 2]> {
    let n = hull.len();
    let step = |k: usize| {
        if forward {
            (k + 1) % n
        } else {
            (k + n - 1) % n
        }
    };
    let (mut at, mut walked, mut last) = (from, 0.0, None);
    for _ in 0..n {
        let next = step(at);
        if on_border(hull[next]) {
            break;
        }
        walked += (hull[next][0] - hull[at][0]).hypot(hull[next][1] - hull[at][1]);
        last = Some(hull[next]);
        at = next;
        if walked >= reach {
            break;
        }
    }
    last
}

/// Where the line from `start` through `end` meets the line from `other_start`
/// through `other_end`, beyond both ends; nothing for lines that do not meet
/// there.
fn meeting(
    start: [f64; 2],
    end: [f64; 2],
    other_start: [f64; 2],
    other_end: [f64; 2],
) -> Option<[f64; 2]> {
    let one = [end[0] - start[0], end[1] - start[1]];
    let other = [other_end[0] - other_start[0], other_end[1] - other_start[1]];
    let cross = one[0] * other[1] - one[1] * other[0];
    if cross.abs() < 1e-9 {
        return None;
    }
    let offset = [other_start[0] - start[0], other_start[1] - start[1]];
    let along_one = (offset[0] * other[1] - offset[1] * other[0]) / cross;
    let along_other = (offset[0] * one[1] - offset[1] * one[0]) / cross;
    (along_one > 1.0 && along_other > 1.0)
        .then(|| [start[0] + along_one * one[0], start[1] + along_one * one[1]])
}

/// The map taking the sheet's four corners in the frame, clockwise, to its
/// rectangle in millimetres; nothing where they place no rectangle.
fn mapping(corners: [[f64; 2]; 4]) -> Option<impl Fn([f64; 2]) -> [f64; 2]> {
    let target = [
        [0.0, 0.0],
        [SHEET_MM[0], 0.0],
        [SHEET_MM[0], SHEET_MM[1]],
        [0.0, SHEET_MM[1]],
    ];
    let mut a = SMatrix::<f64, 8, 8>::zeros();
    let mut b = SVector::<f64, 8>::zeros();
    for (row, ([x, y], [u, v])) in corners.iter().zip(target).enumerate() {
        let (i, j) = (2 * row, 2 * row + 1);
        a.row_mut(i)
            .copy_from_slice(&[*x, *y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y]);
        a.row_mut(j)
            .copy_from_slice(&[0.0, 0.0, 0.0, *x, *y, 1.0, -v * x, -v * y]);
        b[i] = u;
        b[j] = v;
    }
    let h = a.lu().solve(&b)?;
    Some(move |[x, y]: [f64; 2]| {
        let w = h[6].mul_add(x, h[7].mul_add(y, 1.0));
        [
            h[0].mul_add(x, h[1].mul_add(y, h[2])) / w,
            h[3].mul_add(x, h[4].mul_add(y, h[5])) / w,
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::{PastFrame, meeting, past_frame};

    #[test]
    fn two_edges_meet_past_the_border_at_the_hidden_corner() {
        let tip = meeting([0.0, 10.0], [5.0, 5.0], [20.0, 10.0], [15.0, 5.0]);
        assert_eq!(tip, Some([10.0, 0.0]));
        assert_eq!(
            meeting([0.0, 10.0], [5.0, 5.0], [20.0, 10.0], [25.0, 5.0]),
            None
        );
    }

    #[test]
    fn a_square_in_frame_runs_nowhere_past_it_and_a_cut_one_does() {
        let whole = vec![
            [400.0, 100.0],
            [800.0, 100.0],
            [800.0, 500.0],
            [400.0, 500.0],
        ];
        assert!(past_frame(&whole, [1280, 720], 1.0).is_empty());
        // A diamond whose top corner, at (640, -40), the frame cuts off.
        let cut = vec![
            [600.0, 0.0],
            [680.0, 0.0],
            [1000.0, 320.0],
            [640.0, 680.0],
            [280.0, 320.0],
        ];
        let past = past_frame(&cut, [1280, 720], 1.0);
        assert_eq!(past.len(), 1, "{past:?}");
        let PastFrame {
            name,
            corner,
            legs_mm,
            share,
        } = past[0];
        assert_eq!(name, "top");
        assert!(
            (corner[0] - 640.0).abs() < 1.0 && (corner[1] + 40.0).abs() < 1.0,
            "{corner:?}"
        );
        assert!(
            legs_mm.iter().all(|leg| *leg > 5.0 && *leg < 40.0),
            "{legs_mm:?}"
        );
        assert!(share > 0.0 && share < 0.02, "{share}");
        assert!(
            past[0].said().starts_with("top corner, about "),
            "{}",
            past[0].said()
        );
    }
}
