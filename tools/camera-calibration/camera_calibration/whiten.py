r"""Lighten a dark strand a camera frame shows to white, its shading kept.

    uv run --project tools/camera-calibration python -m camera_calibration.whiten \\
        --frame FRAME.jpg --within '1082,190 1095,195 1068,252 1062,264 1050,262 1054,246' \\
        --darker-than 200 --out recolour-FRAME.jpg

A real-print case's frames show the filament the printer was loaded with, and a
bed check's purge strand is as dark as that filament. A case about a strand of
another colour is derived from one: every pixel inside the `--within` polygon,
`x,y` corners separated by spaces, whose luma is below `--darker-than` is the
strand, and each of its channels is taken two thirds of the way to white. Its
shading is kept: a pixel darker than its neighbours stays darker than them, so
the strand keeps its width and its two edges, and reads as a white strand lying
on the sheet. The sheet under the polygon, lighter than the bound, is left as it
was, and so is everything outside it.

The output is a pure function of the inputs: the same frame and arguments give
the same JPEG bytes, which is what lets a test reproduce a committed frame.
Prints the output's path and the pixels lightened; exits 2, naming what and why,
for an argument or file it cannot use.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

import cv2
import numpy as np

from camera_calibration.recolour import polygon

JPEG_QUALITY = 90
"""The output's JPEG quality: high enough that the encoding does not blur the
lightened strand's faint edges into the sheet around it."""

KEPT_SHARE = 3
"""What share of each channel's distance from white a lightened pixel keeps: a
third, so the darkest strand pixel stays visibly darker than the lightest."""


LUMA_TOP = 255
"""The top of the luma scale a bound is given on."""


class WhitenError(ValueError):
    """An argument or file the whitening cannot use."""


def strand_mask(frame: np.ndarray, within: np.ndarray, darker_than: int) -> np.ndarray:
    """The pixels inside `within` whose Rec. 601 luma is below `darker_than`."""
    region = np.zeros(frame.shape[:2], np.uint8)
    cv2.fillPoly(region, [within], 255)
    pixels = frame.astype(np.int32)
    luma = (pixels[..., 2] * 299 + pixels[..., 1] * 587 + pixels[..., 0] * 114) // 1000
    return (region > 0) & (luma < darker_than)


def whitened(frame: np.ndarray, mask: np.ndarray) -> np.ndarray:
    """The frame with each channel under `mask` taken two thirds of the way to white.

    Integer arithmetic throughout, so no platform's rounding moves a pixel.
    """
    out = frame.copy()
    pixels = frame.astype(np.int32)
    out[mask] = (255 - (255 - pixels[mask]) // KEPT_SHARE).astype(np.uint8)
    return out


def _luma(text: str) -> int:
    try:
        value = int(text)
    except ValueError:
        value = -1
    if not 1 <= value <= LUMA_TOP:
        msg = f"{text!r} is not a luma from 1 to {LUMA_TOP}"
        raise argparse.ArgumentTypeError(msg)
    return value


def main(argv: list[str] | None = None) -> int:
    """Write the whitened frame, and say where and how much it lightened."""
    parser = argparse.ArgumentParser(
        prog="camera_calibration.whiten", description=__doc__.split("\n")[0]
    )
    parser.add_argument("--frame", type=Path, required=True, help="the camera frame, a JPEG")
    parser.add_argument(
        "--within",
        type=polygon,
        required=True,
        help="the polygon of pixels the strand lies in, 'x,y x,y x,y ...'",
    )
    parser.add_argument(
        "--darker-than", type=_luma, required=True, help="the luma below which a pixel is strand"
    )
    parser.add_argument("--out", type=Path, required=True, help="where the JPEG is written")
    args = parser.parse_args(argv)
    if args.out.suffix.lower() not in (".jpg", ".jpeg"):
        print(f"camera_calibration.whiten: {args.out} is not a .jpg path", file=sys.stderr)
        return 2
    try:
        frame = cv2.imread(str(args.frame), cv2.IMREAD_COLOR)
        if frame is None:
            msg = f"--frame {args.frame} is no image OpenCV reads"
            raise WhitenError(msg)
        mask = strand_mask(frame, args.within, args.darker_than)
        changed = int(mask.sum())
        if changed == 0:
            msg = (
                f"no pixel of {args.frame} inside the polygon is darker than luma "
                f"{args.darker_than}: nothing would change"
            )
            raise WhitenError(msg)
        written, data = cv2.imencode(
            ".jpg", whitened(frame, mask), [cv2.IMWRITE_JPEG_QUALITY, JPEG_QUALITY]
        )
        # OpenCV answers false only for an encoder it lacks; this build carries
        # libjpeg-turbo, so no test reaches it, and a test that could would have
        # to build OpenCV without JPEG support.
        if not written:
            msg = f"OpenCV could not encode {args.out}"
            raise WhitenError(msg)
        args.out.write_bytes(data.tobytes())
    except WhitenError as error:
        print(f"camera_calibration.whiten: {error}", file=sys.stderr)
        return 2
    except OSError as error:
        where = f"{error.filename}: " if error.filename is not None else ""
        print(f"camera_calibration.whiten: {where}{error.strerror or error}", file=sys.stderr)
        return 2
    print(f"whitened {changed} pixels of {args.frame}; wrote {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
