r"""Refit a camera from a calibration plate's frames, placing every mark itself.

    python -m camera_calibration plate-refit --frames FRAMES.json --gcode PLATE.gcode \
        --start CALIBRATION.json --bed-mm 250x220 --snapshot-url URL \
        --calibrated-at YYYY-MM-DD --out OUT.json --marks-out MARKS.json \
        --verification-image CHECK.jpg --report REPORT.json

The command line, the files and the exit status are a contract a client's
calibration run is built against; the README states them. Exits 0 having written
a calibration that passes every check, 1 when a check refuses — one stderr
sentence naming what to do, `REPORT.json` and the marks written, and no
calibration — and 2 for an invocation it cannot run.
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import sys
import tempfile
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any
from urllib.parse import urlsplit

import cv2
import numpy as np

from camera_calibration import calibration as calibrating
from camera_calibration import coverage, gcode, placement, plate
from camera_calibration import fit as fitting
from camera_calibration.marks import (
    LEAST_FRAMES,
    LEAST_HEIGHT_SPAN_MM,
    LEAST_HEIGHTS,
    LEAST_LANDMARKS,
    LEAST_MARKS,
    Curve,
    LandmarkSpec,
    MarkedFrame,
    Marks,
    MarksError,
    finite_number,
    required_text,
)
from camera_calibration.model import Camera, cross_check

RMS_BOUND_PX = 4.0
"""The most RMS reprojection error a refit is written at: the README's bound on the
committed fit."""

WHOLE_BED_BOUND_PX = 1.0
"""The most either whole-bed figure may read: the README's "a pixel or less" of marks
that fix the camera."""

CASE = "calibration-plate"
"""The `case` every frame of the written marks carries."""

REFUSED = 1
INVOCATION = 2


class RefusedError(Exception):
    """A check refused the refit: the sentence saying what to do next."""


@dataclass(frozen=True)
class PlateFrame:
    """One frame of the plate, as `FRAMES.json` names it."""

    path: Path
    zc_mm: float


@dataclass
class Report:
    """`REPORT.json`: every figure the run reached, and `None` for each it did not."""

    rms_reprojection_px: float | None = None
    worst_mark_px: float | None = None
    marks: int = 0
    frames: int = 0
    whole_bed_surface_px: float | None = None
    whole_bed_40mm_below_px: float | None = None
    uncovered_cells: list[str] | None = None


def load_frames(path: Path) -> list[PlateFrame]:
    """Read and validate `FRAMES.json`.

    Raises:
        MarksError: If it is not JSON of that shape or names a frame that is not a file.
    """
    try:
        doc = json.loads(path.read_text(encoding="utf-8"))
    except UnicodeDecodeError as error:
        msg = f"{path} is not UTF-8 text: {error.reason} at byte {error.start}"
        raise MarksError(msg) from error
    except (OSError, json.JSONDecodeError) as error:
        msg = f"{path}: {error}"
        raise MarksError(msg) from error
    if not isinstance(doc, dict) or not isinstance(doc.get("frames"), list):
        msg = f"{path} carries no `frames` list"
        raise MarksError(msg)
    frames = []
    for index, entry in enumerate(doc["frames"]):
        where = f"{path.name} frames[{index}]"
        if not isinstance(entry, dict):
            msg = f"{where} is not an object"
            raise MarksError(msg)
        frame = path.parent / required_text(entry, "frame", where)
        if not frame.is_file():
            msg = f"{where} names {frame}, which is not a file"
            raise MarksError(msg)
        frames.append(PlateFrame(frame, finite_number(entry.get("zc_mm"), f"{where} zc_mm")))
    if not frames:
        msg = f"{path} names no frame"
        raise MarksError(msg)
    return frames


def _images(frames: list[PlateFrame]) -> list[np.ndarray]:
    images = []
    for frame in frames:
        image = cv2.imread(str(frame.path), cv2.IMREAD_COLOR)
        if image is None:
            msg = f"{frame.path} is not an image this tool can decode"
            raise calibrating.CalibrationError(msg)
        images.append(image)
    sizes = sorted({(image.shape[1], image.shape[0]) for image in images})
    if len(sizes) != 1:
        msg = (
            f"the plate's frames are of {len(sizes)} sizes ({sizes}); a calibration is for "
            f"one stream at one resolution"
        )
        raise calibrating.CalibrationError(msg)
    return images


@dataclass(frozen=True)
class StartLandmark:
    """A landmark the calibration in force carries, with its patch."""

    name: str
    center_px: tuple[float, float]
    patch: np.ndarray


def _start_landmarks(path: Path) -> list[StartLandmark]:
    try:
        document = json.loads(path.read_text(encoding="utf-8"))
        out = []
        for entry in document["landmarks"]:
            center = entry["center_px"]
            try:
                patch = placement.patch(entry["patch_png_base64"])
            except ValueError as error:
                msg = f"--start {path}: landmark {entry['name']!r}: {error}"
                raise calibrating.CalibrationError(msg) from error
            out.append(
                StartLandmark(str(entry["name"]), (float(center[0]), float(center[1])), patch)
            )
    except (ValueError, KeyError, IndexError, TypeError) as error:
        if isinstance(error, calibrating.CalibrationError):
            raise
        msg = f"--start {path} carries no landmarks this tool reads: {error!r}"
        raise calibrating.CalibrationError(msg) from error
    return out


def _relocated(
    landmarks: list[StartLandmark], greys: list[np.ndarray]
) -> tuple[list[list[placement.Located | None]], list[LandmarkSpec]]:
    """Each landmark found on each frame, and where each is now.

    Where it is now is its median place over the frames that show it. A landmark no
    frame shows, or now too near the edge for its patch, is left out.
    """
    found = [
        [placement.locate(grey, one.patch, one.center_px) for grey in greys] for one in landmarks
    ]
    height, width = greys[0].shape
    half = calibrating.PATCH_PX // 2
    now = []
    for one, places in zip(landmarks, found, strict=True):
        seen = [
            place.center_px for place in places if place and place.score >= placement.HIDDEN_BELOW
        ]
        if not seen:
            continue
        u, v = (float(value) for value in np.median(np.array(seen), axis=0))
        if half <= round(u) <= width - half and half <= round(v) <= height - half:
            now.append(LandmarkSpec(one.name, (u, v)))
    return found, now


def _place(
    frames: list[PlateFrame],
    images: list[np.ndarray],
    walls: list[placement.Wall],
    layer_mm: float,
    gcode_path: Path,
    camera: Camera,
    motions: list[np.ndarray],
    landmarks: list[LandmarkSpec],
) -> Marks:
    """Marks on every frame's plate edges, through `camera` and each frame's `motions`."""
    marked = []
    for frame, image, motion in zip(frames, images, motions, strict=True):
        placed = placement.place(image, walls, camera, layer_mm - frame.zc_mm, motion)
        points = np.vstack([np.empty((0, 2)), *placed.px])
        px = tuple((round(float(x), 2), round(float(y), 2)) for x, y in points)
        marked.append(
            MarkedFrame(
                CASE,
                frame.path.name,
                frame.path,
                gcode_path,
                frame.zc_mm,
                (Curve(gcode.Outline.FIRST, layer_mm, px),),
            )
        )
    return Marks(tuple(marked), tuple(landmarks))


def _relative(path: Path, directory: Path) -> str:
    try:
        return Path(os.path.relpath(path.resolve(), directory.resolve())).as_posix()
    except ValueError:  # another drive, on Windows: no relative path reaches it
        return str(path.resolve())


# `Any`: the JSON document `json.dumps` writes, whose members are of every JSON type.
def _marks_document(marks: Marks, directory: Path) -> dict[str, Any]:
    """The marks in the marks file's shape, every path relative to `directory`."""
    return {
        "about": (
            "Plate marks placed by `python -m camera_calibration plate-refit`: each mark's "
            "planned outer wall sampled every 3 mm, projected through a working fit, laid by "
            "a small affine on the dark print around it, and moved along the edge's normal, "
            "at most 3 px, to the strongest dark-to-bright edge that stands out from the "
            "print's own texture."
        ),
        "frames": [
            {
                "case": frame.case,
                "file": frame.file,
                "frame": _relative(frame.frame, directory),
                "gcode": _relative(frame.gcode, directory),
                "zc_mm": frame.zc_mm,
                "curves": [
                    {"what": str(curve.what), "z": curve.z, "px": [list(px) for px in curve.px]}
                    for curve in frame.curves
                ],
            }
            for frame in marks.frames
        ],
        "landmarks": [
            {"name": one.name, "center_px": [one.center_px[0], one.center_px[1]]}
            for one in marks.landmarks
        ],
    }


def _counts(marks: Marks) -> tuple[int, list[float]]:
    """How many points the marks carry, and the distinct heights of the frames carrying any."""
    marked = [frame for frame in marks.frames if any(curve.px for curve in frame.curves)]
    count = sum(len(curve.px) for frame in marked for curve in frame.curves)
    return count, sorted({round(frame.zc_mm, 3) for frame in marked})


def _enough(marks: Marks, report: Report) -> None:
    count, heights = _counts(marks)
    frames = sum(1 for frame in marks.frames if any(curve.px for curve in frame.curves))
    report.marks, report.frames = count, frames
    span = heights[-1] - heights[0] if heights else 0.0
    if (
        count < LEAST_MARKS
        or frames < LEAST_FRAMES
        or len(heights) < LEAST_HEIGHTS
        or span < LEAST_HEIGHT_SPAN_MM
    ):
        msg = (
            f"the plate's edges were found as {count} points on {frames} frames at "
            f"{len(heights)} bed heights spanning {span:.1f} mm, and a fit needs at least "
            f"{LEAST_MARKS} points on {LEAST_FRAMES} frames at {LEAST_HEIGHTS} heights spanning "
            f"{LEAST_HEIGHT_SPAN_MM:g} mm: take one frame of the plate at each of "
            f"{LEAST_FRAMES} or more bed heights spanning at least {LEAST_HEIGHT_SPAN_MM:g} mm, "
            f"name them all in FRAMES.json and run it again"
        )
        raise RefusedError(msg)


def _fit(marks: Marks, size: tuple[int, int], start: Camera, report: Report) -> fitting.Fitted:
    fitted = fitting.fit(marks, size, start)
    probe = np.array([[0, 0, 0], [250, 220, -50], [125, 110, -100], [10, 200, 0]], float)
    # As in the marks fit: unreachable short of this tool's projection ceasing to be OpenCV's.
    if cross_check(fitted.camera, probe) > calibrating.CROSS_CHECK_PX:
        msg = "this tool's projection differs from OpenCV's"
        raise calibrating.CalibrationError(msg)
    report.rms_reprojection_px = fitted.rms_px
    report.worst_mark_px = float(fitted.residuals_px.max())
    report.marks = len(fitted.residuals_px)
    report.frames = len(set(fitted.frames))
    return fitted


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="camera_calibration plate-refit", description=__doc__.split("\n")[0]
    )
    parser.add_argument(
        "--frames", type=Path, required=True, help="the plate's frames, FRAMES.json"
    )
    parser.add_argument("--gcode", type=Path, required=True, help="the plate's sliced G-code")
    parser.add_argument(
        "--start",
        type=Path,
        required=True,
        help="the calibration in force, which the fit starts from",
    )
    parser.add_argument(
        "--bed-mm", type=plate.bed_mm, required=True, help="the printable area, <W>x<D> in mm"
    )
    parser.add_argument(
        "--snapshot-url", required=True, help="the [camera] snapshot_url the frames were taken from"
    )
    parser.add_argument(
        "--calibrated-at",
        type=calibrating.date,
        default=datetime.datetime.now(tz=datetime.UTC).date().isoformat(),
        help="the date the frames were taken (default: today)",
    )
    parser.add_argument("--out", type=Path, required=True, help="where the calibration is written")
    parser.add_argument(
        "--marks-out", type=Path, required=True, help="where the placed marks are written"
    )
    parser.add_argument("--verification-image", type=Path, required=True)
    parser.add_argument("--report", type=Path, required=True, help="where REPORT.json is written")
    return parser


def _outputs(args: argparse.Namespace) -> dict[str, Path]:
    return {
        "--out": args.out,
        "--marks-out": args.marks_out,
        "--verification-image": args.verification_image,
        "--report": args.report,
    }


def _same(one: Path, other: Path) -> bool:
    """Whether two paths name one file: one resolved path, or one file under two names."""
    if one.resolve() == other.resolve():
        return True
    try:
        return one.exists() and other.exists() and one.samefile(other)
    except OSError:
        return False


def _aliasing(outputs: dict[str, Path], inputs: dict[str, Path]) -> str | None:
    """The sentence naming an output that is one of the run's inputs, or `None`."""
    for option, output in outputs.items():
        for source, path in inputs.items():
            if _same(output, path):
                return f"{option} {output} is the run's input {source}: it would be overwritten"
    return None


def _clear_stale(args: argparse.Namespace) -> None:
    """Remove what an earlier run wrote that this run may refuse before rewriting.

    A refusal writes no calibration and may stop before the verification image, so a
    calibration or image left from an earlier run would read as this run's result.
    Every output was checked to be a file, and none of the run's inputs, before this.
    """
    for stale in (args.out, args.verification_image):
        stale.unlink(missing_ok=True)


def _write_atomically(path: Path, text: str) -> None:
    """Write `text` to `path` whole or not at all: a run stopped mid-write leaves no file."""
    handle, partial = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.", suffix=".partial")
    try:
        with os.fdopen(handle, "w", encoding="utf-8", newline="\n") as stream:
            stream.write(text)
        Path(partial).replace(path)
    except BaseException:
        Path(partial).unlink(missing_ok=True)
        raise


def _invocation_error(args: argparse.Namespace) -> str | None:
    """What makes the invocation one this tool cannot run, or `None`."""
    try:
        address = urlsplit(args.snapshot_url)
        # Reading the port refuses one that is no number or past 65535.
        named = address.scheme in ("http", "https") and bool(address.hostname)
        named = named and (address.port is None or address.port > 0)
    except ValueError:
        named = False
    if not named:
        return f"--snapshot-url {args.snapshot_url!r} is not an http(s) address"
    outputs = _outputs(args)
    for option, output in outputs.items():
        if not output.parent.is_dir():
            return f"{output.parent} is not a directory"
        if output.exists() and not output.is_file():
            return f"{option} {output} is not a file this tool may replace"
    named = list(outputs.items())
    for at, (option, output) in enumerate(named):
        for other, path in named[at + 1 :]:
            if _same(output, path):
                return f"{option} and {other} name one file, {output}"
    inputs = {"--frames": args.frames, "--gcode": args.gcode, "--start": args.start}
    clash = _aliasing(outputs, inputs)
    if clash is not None:
        return clash
    if args.verification_image.suffix.lower() not in (".jpg", ".jpeg"):
        return f"{args.verification_image} is not a .jpg path"
    return None


def main(argv: list[str]) -> int:
    """Refit, write what the run reached, and exit with the contract's status."""
    args = _parser().parse_args(argv)
    problem = _invocation_error(args)
    if problem is not None:
        print(f"plate-refit: {problem}", file=sys.stderr)
        return INVOCATION
    report = Report()
    marks: Marks | None = None
    try:
        frames = load_frames(args.frames)
        images = _images(frames)
        size = (images[0].shape[1], images[0].shape[0])
        start = calibrating.start_camera(args.start, size)
        drift_tolerance = _drift_tolerance(args.start)
        layers = gcode.parse(args.gcode)
        walls = placement.walls(layers)
        layer_mm = next(layer.z for layer in layers if layer.segments)
        start_landmarks = _start_landmarks(args.start)
        clash = _aliasing(_outputs(args), {f"frame {frame.path}": frame.path for frame in frames})
        if clash is not None:
            raise calibrating.CalibrationError(clash)
        _clear_stale(args)
    except (MarksError, gcode.GcodeError, calibrating.CalibrationError) as error:
        print(f"plate-refit: {error}", file=sys.stderr)
        return INVOCATION
    except OSError as error:
        where = f"{error.filename}: " if error.filename is not None else ""
        print(f"plate-refit: {where}{error.strerror or error}", file=sys.stderr)
        return INVOCATION
    try:
        greys = [cv2.cvtColor(image, cv2.COLOR_BGR2GRAY) for image in images]
        found, landmarks = _relocated(start_landmarks, greys)
        # A camera that moved moved every landmark with the plate: the landmarks each
        # frame shows give the first guess of where its plate now lies.
        motions = [
            placement.frame_motion(
                [
                    (one.center_px, place.center_px)
                    for one, places in zip(start_landmarks, found, strict=True)
                    if (place := places[number]) is not None
                    and place.score >= placement.HIDDEN_BELOW
                ]
            )
            for number in range(len(frames))
        ]
        marks = _place(frames, images, walls, layer_mm, args.gcode, start, motions, landmarks)
        _enough(marks, report)
        _landmarks_found(landmarks, len(start_landmarks), args.start)
        working = _fit(marks, size, start, report)
        # The working fit has taken up the camera's move: the second placement starts
        # from it, with nothing left for the landmarks to say.
        unmoved = [placement.frame_motion([]) for _ in frames]
        marks = _place(
            frames, images, walls, layer_mm, args.gcode, working.camera, unmoved, landmarks
        )
        _enough(marks, report)
        fitted = _fit(marks, size, start, report)
        _write_marks(marks, args.marks_out)
        calibrating.verification(fitted, marks, images, args.verification_image)
        whole_bed = _check(fitted, marks, size, start, args, report)
        written = calibrating.calibration(
            fitted,
            marks,
            images,
            calibrating.landmarks(marks, images),
            args.snapshot_url,
            args.calibrated_at,
            drift_tolerance,
        )
        _write_atomically(args.out, json.dumps(asdict(written), indent=2) + "\n")
        _write_report(report, args.report)
    except RefusedError as refusal:
        if marks is not None:
            _write_marks(marks, args.marks_out)
        _write_report(report, args.report)
        print(f"plate-refit: {refusal}", file=sys.stderr)
        return REFUSED
    except (MarksError, gcode.GcodeError, calibrating.CalibrationError) as error:
        print(f"plate-refit: {error}", file=sys.stderr)
        return INVOCATION
    except OSError as error:
        where = f"{error.filename}: " if error.filename is not None else ""
        print(f"plate-refit: {where}{error.strerror or error}", file=sys.stderr)
        return INVOCATION
    print(
        f"placed and fitted {report.marks} marks on {report.frames} frames: "
        f"{fitted.rms_px:.2f} px RMS, worst {fitted.residuals_px.max():.2f} px; wrote "
        f"{args.out}, {args.marks_out}, {args.verification_image} and {args.report}"
    )
    print(calibrating.whole_bed_line(*whole_bed))
    return 0


def _landmarks_found(landmarks: list[LandmarkSpec], carried: int, start: Path) -> None:
    if len(landmarks) < LEAST_LANDMARKS:
        msg = (
            f"only {len(landmarks)} of the {carried} chassis landmarks "
            f"{start} carries were found on the frames, and the drift check needs at "
            f"least {LEAST_LANDMARKS}: clear whatever hides the chassis from the camera, or "
            f"start from a calibration whose landmarks this camera still shows, and run it again"
        )
        raise RefusedError(msg)


def _check(
    fitted: fitting.Fitted,
    marks: Marks,
    size: tuple[int, int],
    start: Camera,
    args: argparse.Namespace,
    report: Report,
) -> tuple[float, float]:
    """The tool's checks on a fit, the cheapest first; the whole-bed figures they passed."""
    missing = coverage.uncovered(fitted.matched_mm, args.bed_mm)
    report.uncovered_cells = missing
    if missing:
        msg = (
            f"{calibrating.uncovered(fitted, args.bed_mm)}: take frames in which every "
            f"corner mark of the plate and its centre cross are in view, lowering the bed "
            f"until the back marks are in frame, and run it again"
        )
        raise RefusedError(msg)
    # No test drives this refusal or the whole-bed one below: frames a placement fits
    # past 4 px RMS, or leaves unfixed across the bed, would be a committed set of
    # contrived frames and a minute of fitting each. Both refuse through the same
    # `RefusedError` path whose report, marks and missing calibration the coverage and
    # too-few-frames tests hold, and the README states both bounds.
    if fitted.rms_px > RMS_BOUND_PX:
        msg = (
            f"the fit's RMS reprojection error is {fitted.rms_px:.2f} px, over the "
            f"{RMS_BOUND_PX:g} px bound: open {args.verification_image}, and if its outlines "
            f"sit off the plate, start from a calibration nearer this camera's view, or take "
            f"sharper frames, and run it again"
        )
        raise RefusedError(msg)
    surface, below = calibrating.whole_bed_px(fitted, marks, size, start, args.bed_mm)
    report.whole_bed_surface_px, report.whole_bed_40mm_below_px = surface, below
    if max(surface, below) > WHOLE_BED_BOUND_PX:
        msg = (
            f"the fit and its refits over marks moved {coverage.PERTURBATION_PX:g} px disagree "
            f"by {max(surface, below):.2f} px across the bed, over the {WHOLE_BED_BOUND_PX:g} "
            f"px bound: take frames at more bed heights, with every mark of the plate in view, "
            f"and run it again"
        )
        raise RefusedError(msg)
    return surface, below


def _drift_tolerance(path: Path) -> float:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))["drift_tolerance_px"]
        return finite_number(value, f"--start {path} drift_tolerance_px")
    except (ValueError, KeyError, TypeError) as error:
        msg = f"--start {path} states no drift_tolerance_px: {error}"
        raise calibrating.CalibrationError(msg) from error


def _write_marks(marks: Marks, path: Path) -> None:
    document = _marks_document(marks, path.parent)
    path.write_text(json.dumps(document, indent=1) + "\n", encoding="utf-8")


def _write_report(report: Report, path: Path) -> None:
    path.write_text(json.dumps(asdict(report), indent=2) + "\n", encoding="utf-8")
