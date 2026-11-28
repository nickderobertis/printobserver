r"""Fit one printer's camera from marks on printed parts, and write its calibration.

    uv run --project tools/camera-calibration python -m camera_calibration \\
        --marks MARKS.json --bed-mm 250x220 --snapshot-url URL \\
        --calibrated-at YYYY-MM-DD --out CALIBRATION.json --verification-image CHECK.jpg

Prints one line naming the fit's RMS reprojection error, its worst mark, how many
marks and frames it used and the two files written, then one line of the
whole-bed report: how far the fit and its perturbed refits disagree across the
bed's surface and 40 mm below it. Exits 2, naming what and why, for an argument,
marks or frames it cannot use, marks that leave a corner or the centre of the
bed uncovered, or a file it cannot write.

    uv run --project tools/camera-calibration python -m camera_calibration plate-mass

reports the PLA the committed calibration plate takes, as the
`calibration-plate-filament-grams` budget's figure.
"""

from __future__ import annotations

import argparse
import datetime
import json
import math
import sys
from dataclasses import asdict
from pathlib import Path
from urllib.parse import urlsplit

import numpy as np

from camera_calibration import calibration as calibrating
from camera_calibration import fit as fitting
from camera_calibration import plate
from camera_calibration.gcode import GcodeError
from camera_calibration.marks import MarksError, load
from camera_calibration.model import cross_check


def _positive(text: str) -> float:
    value = float(text)
    if not (math.isfinite(value) and value > 0):
        msg = f"{text} is not a positive number of pixels"
        raise argparse.ArgumentTypeError(msg)
    return value


def main(argv: list[str] | None = None) -> int:
    """Fit, write the calibration and its verification image, and report the fit."""
    arguments = sys.argv[1:] if argv is None else argv
    if arguments[:1] == ["plate-mass"]:
        return plate.mass_main(arguments[1:])
    if arguments[:1] == ["plate-refit"]:
        from camera_calibration import refit

        return refit.main(arguments[1:])
    parser = argparse.ArgumentParser(prog="camera_calibration", description=__doc__.split("\n")[0])
    parser.add_argument("--marks", type=Path, required=True, help="the marks file")
    parser.add_argument(
        "--bed-mm",
        type=plate.bed_mm,
        required=True,
        help="the printable area the marks must cover, <W>x<D> in millimetres",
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
    parser.add_argument("--drift-tolerance-px", type=_positive, default=6.0)
    parser.add_argument("--out", type=Path, required=True, help="where the calibration is written")
    parser.add_argument("--verification-image", type=Path, required=True)
    parser.add_argument(
        "--start",
        type=Path,
        help="an earlier calibration of the same camera, which the fit starts from alone",
    )
    parser.add_argument(
        "--allow-uncovered",
        action="store_true",
        help=(
            "refit a marks file that leaves a corner or the centre of the bed uncovered, "
            "naming what it leaves, rather than refusing it"
        ),
    )
    args = parser.parse_args(arguments)
    try:
        address = urlsplit(args.snapshot_url)
        # Reading the port refuses one that is no number or past 65535.
        named = address.scheme in ("http", "https") and bool(address.hostname)
        named = named and (address.port is None or address.port > 0)
    except ValueError:
        named = False
    if not named:
        print(f"--snapshot-url {args.snapshot_url!r} is not an http(s) address", file=sys.stderr)
        return 2
    for output in (args.out, args.verification_image):
        if not output.parent.is_dir():
            print(f"camera_calibration: {output.parent} is not a directory", file=sys.stderr)
            return 2
    if args.out.resolve() == args.verification_image.resolve():
        print("camera_calibration: --out and --verification-image name one file", file=sys.stderr)
        return 2
    if args.verification_image.suffix.lower() not in (".jpg", ".jpeg"):
        print(f"camera_calibration: {args.verification_image} is not a .jpg path", file=sys.stderr)
        return 2
    try:
        marks = load(args.marks)
        images = calibrating.frames(marks)
        landmarks = calibrating.landmarks(marks, images)
        height, width = images[0].shape[:2]
        start = (
            calibrating.start_camera(args.start, (width, height))
            if args.start is not None
            else None
        )
        fitted = fitting.fit(marks, (width, height), start)
        probe = np.array([[0, 0, 0], [250, 220, -50], [125, 110, -100], [10, 200, 0]], float)
        differs = cross_check(fitted.camera, probe)
        # No test reaches this refusal: it fires only if this tool's projection
        # stopped being OpenCV's fisheye, which would take a code change, and
        # every fit the tests run passes through this same cross-check.
        if differs > calibrating.CROSS_CHECK_PX:
            msg = f"this tool's projection differs from OpenCV's by {differs} px"
            raise calibrating.CalibrationError(msg)
        uncovered = calibrating.uncovered(fitted, args.bed_mm)
        if uncovered is not None and not args.allow_uncovered:
            msg = f"{args.marks}: {uncovered}; nothing was written"
            raise calibrating.CalibrationError(msg)
        written = calibrating.calibration(
            fitted,
            marks,
            images,
            landmarks,
            args.snapshot_url,
            args.calibrated_at,
            args.drift_tolerance_px,
        )
        calibrating.verification(fitted, marks, images, args.verification_image)
        # Both outputs' directories and the image's format are checked before
        # the fit; a write failing after them is answered by the handlers
        # below, which `test_an_output_that_cannot_be_written_after_the_fit_is_refused`
        # drives with a directory standing at each output path.
        args.out.write_text(json.dumps(asdict(written), indent=2) + "\n", encoding="utf-8")
        whole_bed = calibrating.whole_bed_line(
            *calibrating.whole_bed_px(fitted, marks, (width, height), start, args.bed_mm)
        )
    except (MarksError, GcodeError, calibrating.CalibrationError) as error:
        print(f"camera_calibration: {error}", file=sys.stderr)
        return 2
    except OSError as error:
        # `str(error)` quotes the path as a Python literal, doubling every
        # Windows separator; name it as the operator wrote it instead.
        where = f"{error.filename}: " if error.filename is not None else ""
        print(f"camera_calibration: {where}{error.strerror or error}", file=sys.stderr)
        return 2
    print(
        f"fitted {len(fitted.residuals_px)} marks on {len(set(fitted.frames))} frames: "
        f"{fitted.rms_px:.2f} px RMS, worst {fitted.residuals_px.max():.2f} px; "
        f"wrote {args.out} and {args.verification_image}"
    )
    print(whole_bed)
    if uncovered is not None:
        print(
            f"camera_calibration: --allow-uncovered: {uncovered}; trust this fit only near "
            f"its marks",
            file=sys.stderr,
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
