"""The calibration file and what both of this tool's fits share in writing it.

A fit of an operator's marks (`python -m camera_calibration`) and a refit of a
calibration plate's frames (`plate-refit`) cut the same landmark patches, draw the
same verification image, start from the same earlier calibration and hold the fit
to the same coverage and whole-bed report; this module is that common part.
"""

from __future__ import annotations

import argparse
import base64
import datetime
import json
from dataclasses import dataclass
from pathlib import Path

import cv2
import numpy as np

from camera_calibration import coverage, plate
from camera_calibration import fit as fitting
from camera_calibration.marks import Marks
from camera_calibration.model import Camera

SCHEMA_VERSION = 1
PATCH_PX = 48
SEARCH_RADIUS_PX = 96
"""How far from its calibrated place each landmark is searched for, in pixels: the
server searches every landmark this far whatever a file records, the smallest radius
at which a slightly shifted camera's agreeing landmarks are found on every frame."""
ALIGNMENT_MAX_OFFSET_PX = 30.0
CROSS_CHECK_PX = 1e-6
"""How far this tool's projection may lie from OpenCV's before the fit is refused."""


class CalibrationError(ValueError):
    """Frames the calibration cannot be cut from."""


@dataclass(frozen=True)
class LandmarkRecord:
    """One chassis landmark, as the calibration file carries it."""

    name: str
    center_px: list[float]
    patch_png_base64: str
    search_radius_px: int


@dataclass(frozen=True)
class IntrinsicsRecord:
    """The lens: focal lengths, principal point and `k1`-`k4`."""

    fx: float
    fy: float
    cx: float
    cy: float
    k: list[float]


@dataclass(frozen=True)
class BedPoseRecord:
    """The bed's pose seen from the camera, in OpenCV's convention."""

    rotation_rodrigues: list[float]
    translation_mm: list[float]


@dataclass(frozen=True)
class FitRecord:
    """How well the fit went."""

    rms_reprojection_px: float
    frames: int
    calibrated_at: str


@dataclass(frozen=True)
class CalibrationRecord:
    """The calibration file, as `schemas/printobserver-panels/camera-calibration.json` holds it."""

    schema_version: int
    motion: str
    image_size_px: list[int]
    intrinsics: IntrinsicsRecord
    bed_pose: BedPoseRecord
    landmarks: list[LandmarkRecord]
    drift_tolerance_px: float
    camera_snapshot_url: str
    alignment_max_offset_px: float
    fit: FitRecord


def frames(marks: Marks) -> list[np.ndarray]:
    """Every marked frame, decoded, refused unless all are one size and hold their marks."""
    images = []
    for frame in marks.frames:
        image = cv2.imread(str(frame.frame), cv2.IMREAD_COLOR)
        if image is None:
            msg = f"{frame.frame} is not an image this tool can decode"
            raise CalibrationError(msg)
        images.append(image)
    sizes = {(image.shape[1], image.shape[0]) for image in images}
    for frame, image in zip(marks.frames, images, strict=True):
        height, width = image.shape[:2]
        for curve in frame.curves:
            for x, y in curve.px:
                if not (0 <= x < width and 0 <= y < height):
                    msg = f"{frame.frame} is {width}x{height}, and a mark on it is at ({x}, {y})"
                    raise CalibrationError(msg)
    if len(sizes) != 1:
        msg = (
            f"the marked frames are of {len(sizes)} sizes ({sorted(sizes)}); a calibration "
            f"is for one stream at one resolution, so mark frames of one size"
        )
        raise CalibrationError(msg)
    return images


def landmarks(marks: Marks, images: list[np.ndarray]) -> list[LandmarkRecord]:
    """Each landmark's patch, cut from the per-pixel median of the marked frames."""
    grey = np.median(np.stack([cv2.cvtColor(image, cv2.COLOR_BGR2GRAY) for image in images]), 0)
    grey = grey.astype(np.uint8)
    half = PATCH_PX // 2
    out: list[LandmarkRecord] = []
    height, width = grey.shape
    for landmark in marks.landmarks:
        u, v = (round(value) for value in landmark.center_px)
        inside = half <= u <= width - half and half <= v <= height - half
        patch = grey[v - half : v + half, u - half : u + half] if inside else None
        if patch is None or patch.shape != (PATCH_PX, PATCH_PX):
            msg = f"landmark {landmark.name} at {landmark.center_px} is too near the frame's edge"
            raise CalibrationError(msg)
        ok, png = cv2.imencode(".png", patch)
        # No test reaches this: OpenCV encodes any 8-bit grey patch as PNG, so
        # it would take a broken OpenCV; the refit tests encode every landmark.
        if not ok:
            msg = f"landmark {landmark.name}'s patch could not be encoded"
            raise CalibrationError(msg)
        out.append(
            LandmarkRecord(
                name=landmark.name,
                center_px=[float(u), float(v)],
                patch_png_base64=base64.b64encode(png.tobytes()).decode("ascii"),
                search_radius_px=SEARCH_RADIUS_PX,
            )
        )
    return out


def verification(
    fitted: fitting.Fitted, marks: Marks, images: list[np.ndarray], path: Path
) -> None:
    """Every frame, its fitted outlines in green and its marks in red, tiled."""
    observed = fitting.observations(marks)
    tiles = []
    for number, image in enumerate(images):
        drawn = image.copy()
        for one in (one for one in observed if one.frame == number):
            world = one.segments
            ends = np.hstack(
                [fitted.camera.project(world[:, :3]), fitted.camera.project(world[:, 3:])]
            )
            for x0, y0, x1, y1 in ends[~np.isnan(ends).any(axis=1)]:
                cv2.line(drawn, (round(x0), round(y0)), (round(x1), round(y1)), (0, 200, 0), 1)
        for one in (one for one in observed if one.frame == number):
            cv2.drawMarker(
                drawn, (round(one.px[0]), round(one.px[1])), (0, 0, 255), cv2.MARKER_CROSS, 18, 2
            )
        tiles.append(cv2.resize(drawn, (960, 540)))
    while len(tiles) % 2:
        tiles.append(np.zeros_like(tiles[0]))
    rows = [np.hstack(tiles[at : at + 2]) for at in range(0, len(tiles), 2)]
    try:
        written = cv2.imwrite(str(path), np.vstack(rows), [cv2.IMWRITE_JPEG_QUALITY, 85])
    except cv2.error as error:
        written = False
        reason = str(error).strip().splitlines()[-1] if str(error).strip() else "OpenCV refused it"
    else:
        reason = "OpenCV wrote nothing"
    if not written:
        msg = f"{path} could not be written: {reason}"
        raise CalibrationError(msg)


def calibration(
    fitted: fitting.Fitted,
    marks: Marks,
    images: list[np.ndarray],
    landmarks: list[LandmarkRecord],
    snapshot_url: str,
    calibrated_at: str,
    drift_tolerance_px: float,
) -> CalibrationRecord:
    """The calibration file's contents."""
    camera = fitted.camera
    height, width = images[0].shape[:2]
    return CalibrationRecord(
        schema_version=SCHEMA_VERSION,
        motion="bed-z",
        image_size_px=[width, height],
        intrinsics=IntrinsicsRecord(
            fx=camera.fx, fy=camera.fy, cx=camera.cx, cy=camera.cy, k=[camera.k1, 0.0, 0.0, 0.0]
        ),
        bed_pose=BedPoseRecord(
            rotation_rodrigues=[float(value) for value in camera.rvec],
            translation_mm=[float(value) for value in camera.tvec],
        ),
        landmarks=landmarks,
        drift_tolerance_px=drift_tolerance_px,
        camera_snapshot_url=snapshot_url,
        alignment_max_offset_px=ALIGNMENT_MAX_OFFSET_PX,
        fit=FitRecord(
            rms_reprojection_px=fitted.rms_px,
            frames=len(set(fitted.frames)),
            calibrated_at=calibrated_at,
        ),
    )


def date(text: str) -> str:
    """A `--calibrated-at` date, refused unless it is YYYY-MM-DD."""
    try:
        return datetime.date.fromisoformat(text).isoformat()
    except ValueError as error:
        msg = f"--calibrated-at is {text!r}, not a YYYY-MM-DD date"
        raise argparse.ArgumentTypeError(msg) from error


def start_camera(path: Path, size: tuple[int, int]) -> Camera:
    """The camera an earlier calibration file states, which the fit starts from."""
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
        lens, pose = document["intrinsics"], document["bed_pose"]
        stated = (int(document["image_size_px"][0]), int(document["image_size_px"][1]))
        camera = Camera(
            float(lens["fx"]),
            float(lens["fy"]),
            float(lens["cx"]),
            float(lens["cy"]),
            float(lens["k"][0]),
            np.array([float(value) for value in pose["rotation_rodrigues"]]),
            np.array([float(value) for value in pose["translation_mm"]]),
        )
    except (ValueError, KeyError, IndexError, TypeError) as error:
        msg = f"--start {path} is no calibration file this tool reads: {error!r}"
        raise CalibrationError(msg) from error
    if camera.rvec.shape != (3,) or camera.tvec.shape != (3,):
        msg = f"--start {path} states no three-component bed pose"
        raise CalibrationError(msg)
    if stated != size:
        msg = (
            f"--start {path} is a calibration of {stated[0]}x{stated[1]} frames, and the marked "
            f"frames are {size[0]}x{size[1]}: a start is a calibration of the same stream"
        )
        raise CalibrationError(msg)
    return camera


def uncovered(fitted: fitting.Fitted, bed: plate.Bed) -> str | None:
    """What the matched marks leave uncovered of the bed, said in a sentence, or `None`."""
    missing = coverage.uncovered(fitted.matched_mm, bed)
    if not missing:
        return None
    cells = ", ".join(missing)
    return (
        f"the matched marks reach none of the {cells} cell{'s' * (len(missing) > 1)} of a "
        f"{coverage.CELLS} x {coverage.CELLS} grid over the {bed.width_mm:g} x {bed.depth_mm:g} mm "
        f"printable area; a fit needs marks in the bed's four corner cells and its centre "
        f"cell, as the calibration plate's marks lie"
    )


def whole_bed_px(
    fitted: fitting.Fitted,
    marks: Marks,
    size: tuple[int, int],
    start: Camera | None,
    bed: plate.Bed,
) -> tuple[float, float]:
    """The whole-bed report's two figures: the fit against its refits over perturbed marks.

    The first is on the bed's surface, the second `coverage.REPORT_BELOW_MM` below it.

    A refit of a fit made from the grid of starts starts from the grid's start
    the fit refined. Each start's fit is its own, so that is the refit the
    whole grid would make whenever the same start still fits the moved marks
    best, as a mark moved a hundredth of a pixel leaves it; the grid is fitted
    once per run rather than once per refit.
    """
    grid = fitting.GRID if fitted.grid_start is None else (fitted.grid_start,)
    alternatives = [
        fitting.fit(coverage.perturbed(marks, seed), size, start, grid).camera
        for seed in coverage.PERTURBATION_SEEDS
    ]
    surface = coverage.disagreement_px(fitted.camera, alternatives, coverage.grid(bed, 0.0))
    below = coverage.disagreement_px(
        fitted.camera, alternatives, coverage.grid(bed, -coverage.REPORT_BELOW_MM)
    )
    return surface, below


def whole_bed_line(surface: float, below: float) -> str:
    """The whole-bed report as the fit prints it."""
    return (
        f"whole bed, {coverage.REPORT_GRID} x {coverage.REPORT_GRID} grid: the fit and its "
        f"{len(coverage.PERTURBATION_SEEDS)} refits over marks moved {coverage.PERTURBATION_PX:g} "
        f"px disagree by at most {surface:.2f} px on the bed's surface and {below:.2f} px "
        f"{coverage.REPORT_BELOW_MM:g} mm below it"
    )
