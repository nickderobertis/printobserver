"""Marks placed on a calibration plate's frames by the tool itself, with no hand.

Each plate mark's planned outer wall, read from the plate's slice, is sampled
every `SAMPLE_MM` and projected through a working fit. The projected outline of
each mark is moved by a small affine onto the dark print around it, and each
sample then along the edge's normal, at most `EDGE_SEARCH_PX`, to the strongest
dark-to-bright edge. A sample whose edge stands no clearer than the mark's own
glittering texture is dropped rather than marked.

The chassis landmarks are found again on the frames the way the service's drift
check finds them (`crates/printobserver-panels/src/drift.rs`): a normalised
correlation of each landmark's patch within `calibration.SEARCH_RADIUS_PX` of its place, a
score under `HIDDEN_BELOW` meaning the landmark is hidden. A camera that moved
moves every landmark and the plate with it, so the landmarks found on a frame
also give the first guess of how far that frame's plate moved.
"""

from __future__ import annotations

import base64
from dataclasses import dataclass

import cv2
import numpy as np

from camera_calibration import calibration as calibrating
from camera_calibration import gcode
from camera_calibration.model import Camera

SAMPLE_MM = 3.0
"""How far apart along a mark's planned outer wall its samples lie."""

EDGE_SEARCH_PX = 3.0
"""How far along the edge's normal a sample may move to the edge it marks."""

HIDDEN_BELOW = 0.6
"""The drift check's correlation under which a landmark counts as hidden: `drift.rs`'s
`HIDDEN_BELOW`."""

SMOOTHING_PX = 1.5
"""The blur the edges are read through: wide enough to average the print's glitter,
narrow against the 15 px or more a plate mark is across."""

PROBES_PX = (2.0, 3.0, 4.0)
"""How far either side of an edge the print and the sheet are read to test its contrast."""

FRAME_SEARCH_PX = 24
"""How far, beyond the landmarks' guess, a whole frame's plate is searched for."""

MARK_SHIFT_PX = 3.0
"""How far one mark's outline may move from where the frame's plate puts it. Kept
small: a mark's own print can look wider than its planned wall on one arm, and an
outline free to move further slides onto that arm's far edge."""

MARK_STRAIN = 0.03
"""How far one mark's affine may stretch, shear or turn its projected outline."""

TEXTURE_SIGMAS = 2.0
"""How many of the mark's own texture's standard deviations an edge must stand
out by, from print to sheet, to be marked."""

LEAST_CONTRAST = 12.0
"""The least grey step, print to sheet, an edge is marked at, whatever the texture."""

FOOTPRINT_STEP_MM = 0.5
"""The grid a mark's print and the sheet around it are read on while it is laid."""

FOOTPRINT_CLEAR_MM = 1.0
"""How far from a mark's wall a point of its print or of the sheet around it lies, so
that a projection a few pixels off still reads print as print and sheet as sheet."""

FOOTPRINT_BAND_MM = 4.0
"""How far from a mark's wall the band of sheet around it reaches: less than the
plate's 5 mm inset, so it stays on the printable area."""

MARGIN_PX = 8.0
"""How far inside the frame's border a sample must project to be read."""


@dataclass(frozen=True)
class Wall:
    """One plate mark's planned outer wall, sampled: points and outward normals on the bed."""

    points_mm: np.ndarray
    """Each sample (N, 2) in the bed frame."""
    normals: np.ndarray
    """Each sample's outward unit normal (N, 2) in the bed frame."""
    inside_mm: np.ndarray
    """Points (I, 2) of the bed the mark's print covers, clear of its wall."""
    around_mm: np.ndarray
    """Points (A, 2) of the bare sheet in a band around the mark, clear of its wall."""


def _footprint(run: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Points inside a closed wall, and in the band of sheet around it.

    Both lie on a `FOOTPRINT_STEP_MM` grid, each at least `FOOTPRINT_CLEAR_MM` from the wall.
    """
    scale = 1.0 / FOOTPRINT_STEP_MM
    origin = run.min(axis=0) - FOOTPRINT_BAND_MM - 1.0
    extent = np.ceil((run.max(axis=0) + FOOTPRINT_BAND_MM + 1.0 - origin) * scale).astype(int)
    mask = np.zeros((int(extent[1]) + 1, int(extent[0]) + 1), np.uint8)
    polygon = np.round((run - origin) * scale * 16).astype(np.int32)
    cv2.fillPoly(mask, [polygon], 1, cv2.LINE_8, 4)
    inside = cv2.distanceTransform(mask, cv2.DIST_L2, 5) * FOOTPRINT_STEP_MM
    outside = cv2.distanceTransform(1 - mask, cv2.DIST_L2, 5) * FOOTPRINT_STEP_MM
    rows, columns = np.indices(mask.shape)
    grid = np.column_stack([columns.ravel(), rows.ravel()]) * FOOTPRINT_STEP_MM + origin
    clear_inside = inside.ravel() >= FOOTPRINT_CLEAR_MM
    band = (outside.ravel() >= FOOTPRINT_CLEAR_MM) & (outside.ravel() <= FOOTPRINT_BAND_MM)
    return grid[clear_inside], grid[band]


@dataclass(frozen=True)
class Located:
    """Where a landmark was found on one frame, and how well its patch correlated there."""

    center_px: tuple[float, float]
    score: float


def _runs(segments: list[tuple[float, float, float, float]]) -> list[np.ndarray]:
    """The segments chained into polylines (N, 2).

    A run ends where the next segment does not start at its end.
    """
    runs: list[list[tuple[float, float]]] = []
    for x0, y0, x1, y1 in segments:
        if runs and np.hypot(runs[-1][-1][0] - x0, runs[-1][-1][1] - y0) < 1e-3:
            runs[-1].append((x1, y1))
        else:
            runs.append([(x0, y0), (x1, y1)])
    return [np.asarray(run, float) for run in runs if len(run) >= 3]


def walls(layers: list[gcode.Layer]) -> list[Wall]:
    """Each plate mark's outer wall on the slice's first layer, sampled every `SAMPLE_MM`.

    Raises:
        gcode.GcodeError: If the first layer plans no outer wall.
    """
    first = next((layer for layer in layers if layer.segments), None)
    if first is None or not first.outer:
        msg = "the slice's first layer plans no outer wall: no calibration plate's slice"
        raise gcode.GcodeError(msg)
    out = []
    for run in _runs(first.outer):
        closed = np.vstack([run, run[:1]])
        area = float(np.sum(closed[:-1, 0] * closed[1:, 1] - closed[1:, 0] * closed[:-1, 1]))
        steps = np.diff(run, axis=0)
        lengths = np.hypot(steps[:, 0], steps[:, 1])
        keep = lengths > 1e-9
        steps, lengths = steps[keep], lengths[keep]
        starts = np.concatenate([[0.0], np.cumsum(lengths)[:-1]])
        total = float(lengths.sum())
        if total < SAMPLE_MM:
            continue
        along = np.arange(SAMPLE_MM / 2, total, SAMPLE_MM)
        index = np.searchsorted(starts, along, side="right") - 1
        tangent = steps[index] / lengths[index, None]
        points = run[:-1][keep][index] + tangent * (along - starts[index])[:, None]
        # Counter-clockwise, the outside is on the right of the direction of travel.
        normal = np.column_stack([tangent[:, 1], -tangent[:, 0]]) * (1.0 if area > 0 else -1.0)
        out.append(Wall(points, normal, *_footprint(run)))
    if not out:
        msg = "the slice's first layer plans no outer wall long enough to sample"
        raise gcode.GcodeError(msg)
    return out


def patch(encoded: str) -> np.ndarray:
    """A landmark's grey patch, from the calibration file's base64 PNG.

    Raises:
        ValueError: If the text is no base64 PNG of a grey patch.
    """
    try:
        data = base64.b64decode(encoded, validate=True)
    except ValueError as error:
        msg = f"its patch is no base64 text: {error}"
        raise ValueError(msg) from error
    decoded = cv2.imdecode(np.frombuffer(data, np.uint8), cv2.IMREAD_GRAYSCALE)
    if decoded is None or min(decoded.shape) < 3:
        msg = "its patch is no PNG image this tool can decode"
        raise ValueError(msg)
    return decoded


def locate(grey: np.ndarray, template: np.ndarray, center: tuple[float, float]) -> Located | None:
    """The drift check's search for a landmark's patch near `center`, or `None` off the frame.

    The best normalised correlation within `calibration.SEARCH_RADIUS_PX` of the patch's
    calibrated place, refined to a fraction of a pixel by a parabola through
    its neighbours along each axis, as `drift.rs`'s `refined_peak` does.
    """
    ph, pw = template.shape
    fh, fw = grey.shape
    left, top = round(center[0]) - pw // 2, round(center[1]) - ph // 2
    x0, y0 = max(0, left - calibrating.SEARCH_RADIUS_PX), max(0, top - calibrating.SEARCH_RADIUS_PX)
    x1 = min(fw, left + calibrating.SEARCH_RADIUS_PX + pw)
    y1 = min(fh, top + calibrating.SEARCH_RADIUS_PX + ph)
    if x1 - x0 < pw or y1 - y0 < ph or float(template.std()) < 1e-3:
        return None
    scores = cv2.matchTemplate(grey[y0:y1, x0:x1], template, cv2.TM_CCOEFF_NORMED)
    scores = np.nan_to_num(scores, nan=-1.0, posinf=-1.0, neginf=-1.0)
    row, column = np.unravel_index(int(np.argmax(scores)), scores.shape)
    best = float(scores[row, column])

    def refined(before: float | None, after: float | None) -> float:
        if before is None or after is None:
            return 0.0
        curve = before - 2.0 * best + after
        return 0.5 * (before - after) / curve if abs(curve) > 1e-9 else 0.0

    height, width = scores.shape
    sub_x = refined(
        float(scores[row, column - 1]) if column > 0 else None,
        float(scores[row, column + 1]) if column + 1 < width else None,
    )
    sub_y = refined(
        float(scores[row - 1, column]) if row > 0 else None,
        float(scores[row + 1, column]) if row + 1 < height else None,
    )
    found_left, found_top = x0 + column + sub_x, y0 + row + sub_y
    return Located(
        (center[0] + found_left - left, center[1] + found_top - top),
        best,
    )


def frame_motion(
    found: list[tuple[tuple[float, float], tuple[float, float]]],
) -> np.ndarray:
    """The similarity (2, 3) carrying calibrated landmark places to where a frame shows them.

    One landmark gives a shift alone, and none gives no motion at all.
    """
    if not found:
        return np.hstack([np.eye(2), np.zeros((2, 1))])
    source = np.array([one[0] for one in found], float)
    target = np.array([one[1] for one in found], float)
    if len(found) == 1:
        return np.hstack([np.eye(2), (target - source).T])
    # The least-squares similarity (Umeyama's, with no reflection).
    mean_s, mean_t = source.mean(0), target.mean(0)
    s, t = source - mean_s, target - mean_t
    a = float((s * t).sum())
    b = float((s[:, 0] * t[:, 1] - s[:, 1] * t[:, 0]).sum())
    spread = float((s * s).sum())
    if spread < 1e-9:
        return np.hstack([np.eye(2), (mean_t - mean_s)[:, None]])
    linear = np.array([[a, -b], [b, a]]) / spread
    return np.hstack([linear, (mean_t - linear @ mean_s)[:, None]])


def _apply(motion: np.ndarray, points: np.ndarray) -> np.ndarray:
    return points @ motion[:, :2].T + motion[:, 2]


def _sample(image: np.ndarray, points: np.ndarray) -> np.ndarray:
    """Bilinear grey values of `image` at pixel points (..., 2)."""
    flat = points.reshape(-1, 2).astype(np.float32)
    values = cv2.remap(
        image,
        flat[:, 0].reshape(-1, 1),
        flat[:, 1].reshape(-1, 1),
        cv2.INTER_LINEAR,
        borderMode=cv2.BORDER_REPLICATE,
    )
    return values.reshape(points.shape[:-1])


@dataclass(frozen=True)
class Projected:
    """One mark's samples on one frame: pixels and unit outward normals in the image."""

    px: np.ndarray
    normals: np.ndarray


@dataclass(frozen=True)
class Footprint:
    """One mark as a frame shows it.

    Its wall's samples, and pixels of its print and of the sheet around it.
    """

    wall: Projected
    inside_px: np.ndarray
    around_px: np.ndarray

    def moved(self, motion: np.ndarray) -> Footprint:
        """The footprint carried by the affine `motion` (2, 3)."""
        turned = self.wall.normals @ np.linalg.inv(motion[:, :2])
        return Footprint(
            Projected(
                _apply(motion, self.wall.px),
                turned / np.linalg.norm(turned, axis=1, keepdims=True),
            ),
            _apply(motion, self.inside_px),
            _apply(motion, self.around_px),
        )

    def score(self, image: np.ndarray) -> float:
        """How much brighter the sheet around the mark is than its print, in grey levels."""
        if len(self.inside_px) == 0 or len(self.around_px) == 0:
            return -np.inf
        return float(
            np.mean(_sample(image, self.around_px)) - np.mean(_sample(image, self.inside_px))
        )


def _in_frame(px: np.ndarray, size: tuple[int, int]) -> np.ndarray:
    return (
        ~np.isnan(px).any(axis=1)
        & (px[:, 0] >= MARGIN_PX)
        & (px[:, 0] < size[0] - MARGIN_PX)
        & (px[:, 1] >= MARGIN_PX)
        & (px[:, 1] < size[1] - MARGIN_PX)
    )


def project(wall: Wall, camera: Camera, height_mm: float, size: tuple[int, int]) -> Footprint:
    """A mark as `camera` sees it with the plate's top at world height `height_mm`.

    Only points projecting inside the frame, `MARGIN_PX` from its border, are kept.
    """

    def lifted(points: np.ndarray) -> np.ndarray:
        return np.hstack([points, np.full((len(points), 1), height_mm)])

    at = camera.project(lifted(wall.points_mm))
    out = camera.project(lifted(wall.points_mm + 0.5 * wall.normals))
    direction = out - at
    length = np.linalg.norm(direction, axis=1)
    kept = _in_frame(at, size) & ~np.isnan(out).any(axis=1) & (length > 1e-6)
    inside = camera.project(lifted(wall.inside_mm))
    around = camera.project(lifted(wall.around_mm))
    return Footprint(
        Projected(at[kept], direction[kept] / length[kept, None]),
        inside[_in_frame(inside, size)],
        around[_in_frame(around, size)],
    )


def _shifted(motion: np.ndarray, shift: np.ndarray) -> np.ndarray:
    return np.hstack([motion[:, :2], (motion[:, 2] + shift)[:, None]])


def _search_shift(
    image: np.ndarray, footprints: list[Footprint], radius: int, step: int
) -> np.ndarray:
    """The whole-pixel shift within `radius` that best lays the footprints on their prints.

    It tries every `step` pixels, then every pixel about the best of those.
    """
    identity = np.hstack([np.eye(2), np.zeros((2, 1))])
    best, chosen = -np.inf, np.zeros(2)
    for stride, reach in ((step, radius), (1, step - 1)):
        centre = chosen.copy()
        for dy in range(-reach, reach + 1, stride):
            for dx in range(-reach, reach + 1, stride):
                shift = centre + np.array([dx, dy])
                if np.abs(shift).max() > radius:
                    continue
                moved = [one.moved(_shifted(identity, shift)) for one in footprints]
                score = float(np.mean([one.score(image) for one in moved]))
                if score > best:
                    best, chosen = score, shift
    return chosen


def _affine(image: np.ndarray, footprint: Footprint) -> np.ndarray:
    """The small affine (2, 3), about the mark's centre, that best lays it on its print."""
    from scipy.optimize import minimize

    centre = footprint.inside_px.mean(axis=0)
    bound = np.array([*([MARK_STRAIN] * 4), MARK_SHIFT_PX, MARK_SHIFT_PX])

    def motion(x: np.ndarray) -> np.ndarray:
        x = np.clip(x, -bound, bound)
        linear = np.eye(2) + x[:4].reshape(2, 2)
        return np.hstack([linear, (centre + x[4:] - linear @ centre)[:, None]])

    solved = minimize(
        lambda x: -footprint.moved(motion(x)).score(image),
        np.zeros(6),
        method="Powell",
        bounds=list(zip(-bound, bound, strict=True)),
        options={"xtol": 1e-2, "ftol": 1e-3, "maxfev": 600},
    )
    return motion(solved.x)


def _edges(image: np.ndarray, projected: Projected, texture: float) -> np.ndarray:
    """Each sample moved along its normal to the strongest dark-to-bright edge, or dropped.

    The edge is looked for within `EDGE_SEARCH_PX`; the result is the (M, 2) pixels of the
    samples kept.
    """
    if len(projected.px) == 0:
        return np.empty((0, 2))
    offsets = np.arange(-EDGE_SEARCH_PX - 1.0, EDGE_SEARCH_PX + 1.0 + 1e-9, 0.25)
    along = projected.px[:, None, :] + offsets[None, :, None] * projected.normals[:, None, :]
    profile = _sample(image, along)
    slope = np.gradient(profile, offsets, axis=1)
    within = np.abs(offsets) <= EDGE_SEARCH_PX + 1e-9
    slope_within = np.where(within[None, :], slope, -np.inf)
    peak = np.argmax(slope_within, axis=1)
    rows = np.arange(len(peak))
    before = slope[rows, np.maximum(peak - 1, 0)]
    after = slope[rows, np.minimum(peak + 1, len(offsets) - 1)]
    best = slope[rows, peak]
    curve = before - 2 * best + after
    sub = np.where(np.abs(curve) > 1e-9, 0.5 * (before - after) / np.where(curve == 0, 1, curve), 0)
    at = offsets[peak] + np.clip(sub, -0.5, 0.5) * (offsets[1] - offsets[0])
    interior = (peak > np.argmax(within)) & (peak < len(offsets) - 1 - np.argmax(within[::-1]))
    edge = projected.px + at[:, None] * projected.normals
    step = _step(image, Projected(edge, projected.normals))
    clear = step >= max(LEAST_CONTRAST, TEXTURE_SIGMAS * texture)
    return edge[interior & clear]


def _step(
    image: np.ndarray, projected: Projected, probes: tuple[float, ...] = PROBES_PX
) -> np.ndarray:
    """Each sample's grey step from the print just inside it to the sheet just outside."""
    outside = np.mean([_sample(image, projected.px + d * projected.normals) for d in probes], 0)
    inside = np.mean([_sample(image, projected.px - d * projected.normals) for d in probes], 0)
    return outside - inside


def _texture(image: np.ndarray, projected: Projected) -> float:
    """The spread of the print's own grey values, as the edges are read, just inside its outline."""
    inside = np.concatenate(
        [_sample(image, projected.px - depth * projected.normals) for depth in (3.0, 4.0, 5.0)]
    )
    return float(np.std(inside)) if len(inside) else 0.0


@dataclass(frozen=True)
class FramePlacement:
    """What was placed on one frame: every kept sample's pixel, mark by mark."""

    px: list[np.ndarray]
    """Each wall's kept pixels (M, 2), in `walls` order."""


def place(
    image: np.ndarray,
    walls_mm: list[Wall],
    camera: Camera,
    height_mm: float,
    motion: np.ndarray,
) -> FramePlacement:
    """Marks on one frame's plate edges, starting from `camera`'s projection moved by `motion`.

    `height_mm` is the world height of the plate's top on this frame: its layer's
    height less the bed's drop. The whole plate is first searched for within
    `FRAME_SEARCH_PX` of `motion`, then each mark is laid on its own print.
    """
    raw = cv2.cvtColor(image, cv2.COLOR_BGR2GRAY).astype(np.float32)
    smooth = cv2.GaussianBlur(raw, (0, 0), SMOOTHING_PX)
    size = (image.shape[1], image.shape[0])
    footprints = [project(wall, camera, height_mm, size).moved(motion) for wall in walls_mm]
    laid_out = [one for one in footprints if len(one.inside_px) and len(one.around_px)]
    if not laid_out:
        return FramePlacement([np.empty((0, 2)) for _ in walls_mm])
    shift = _search_shift(smooth, laid_out, FRAME_SEARCH_PX, 4)
    identity = np.hstack([np.eye(2), np.zeros((2, 1))])
    out = []
    for one in footprints:
        if len(one.wall.px) < 3 or len(one.inside_px) == 0 or len(one.around_px) == 0:
            out.append(np.empty((0, 2)))
            continue
        own = one.moved(_shifted(identity, shift))
        laid = own.moved(_affine(smooth, own)).wall
        out.append(_edges(smooth, laid, _texture(smooth, laid)))
    return FramePlacement(out)
