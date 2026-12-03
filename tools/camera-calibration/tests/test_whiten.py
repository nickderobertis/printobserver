"""The whitening the bed check's white-strand frame was made by, run as committed.

The case's frames are Git LFS objects and no gate test reads a case's LFS bytes,
so the reproduction runs over the plain copy of the source frame the repository
commits for tests, under `crates/printobserver-panels/tests/fixtures/frames/`,
first held to be the case's own frame by its sha256, which is the object id the
case's pointer names. The output is then held, byte for byte, to the committed
frame the same way. `WHITE` is the recipe the frame was made by.
"""

from __future__ import annotations

import hashlib
import json
import re
from pathlib import Path

import cv2
import numpy as np
import pytest
from camera_calibration import whiten

TOOL = Path(__file__).resolve().parents[1]
ROOT = TOOL.parents[1]
CASE = ROOT / "tests" / "real-prints" / "bed-clear-check"
FRAMES = ROOT / "crates" / "printobserver-panels" / "tests" / "fixtures" / "frames"
SOURCE = "clear-04-heating-before-first-layer-2044.jpg"
WHITE = "recolour-clear-04-white-purge-strand-2044.jpg"
PLAIN_SOURCE = FRAMES / "bed-clear-check" / SOURCE
#: The polygon the purge strand by the right clip lies in, and the luma below
#: which a pixel inside it is strand rather than sheet.
WITHIN = "1082,190 1095,195 1068,252 1062,264 1050,262 1054,246"
DARKER_THAN = "200"
#: How a recoloured frame's label names its source, as `checks_real_prints` reads it.
RECOLOURED_FROM = re.compile(r"recoloured afterwards from (?P<source>[^\s,;]+)")
POINTER_OID = re.compile(rb"\noid sha256:(?P<oid>[0-9a-f]{64})\n")
#: Points on the strand, and dark points beside it outside the polygon, in the frame.
ON_THE_STRAND = ((1084, 199), (1076, 215), (1063, 235))
ON_THE_CLIP = ((1091, 207), (1084, 243))


def equal(actual: object, expected: object, *, describing: str) -> None:
    """Fail unless two values are equal."""
    if actual != expected:
        message = f"{describing}: {actual!r} is not {expected!r}"
        raise AssertionError(message)


def contains(whole: str, part: str, *, describing: str) -> None:
    """Fail unless text carries a part."""
    if part not in whole:
        message = f"{describing} does not say {part!r}: {whole!r}"
        raise AssertionError(message)


def stands_for(path: Path) -> str:
    """The sha256 of the file a case's path holds: its pointer's object id, or its own bytes'."""
    data = path.read_bytes()
    named = POINTER_OID.search(data) if data.startswith(b"version https://git-lfs") else None
    return named["oid"].decode() if named else hashlib.sha256(data).hexdigest()


def arguments(out: Path, frame: Path = PLAIN_SOURCE) -> list[str]:
    """The command line the white frame was made by, writing to `out`."""
    return [
        "--frame",
        str(frame),
        "--within",
        WITHIN,
        "--darker-than",
        DARKER_THAN,
        "--out",
        str(out),
    ]


def luma(path: Path) -> np.ndarray:
    """Each pixel's Rec. 601 luma, of a JPEG decoded."""
    picture = cv2.imread(str(path))
    if picture is None:
        message = f"{path} is no image OpenCV reads"
        raise AssertionError(message)
    pixels = picture.astype(int)
    return (pixels[..., 2] * 299 + pixels[..., 1] * 587 + pixels[..., 0] * 114) // 1000


def test_the_white_strand_frame_is_its_source_whitened_byte_for_byte(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    """The case's label names the frame and the recipe, and the command remakes it exactly."""
    document = json.loads((CASE / "case.json").read_text(encoding="utf-8"))
    label = next(frame["label"] for frame in document["frames"] if frame["file"] == WHITE)
    named = RECOLOURED_FROM.search(label)
    equal(named["source"] if named else None, SOURCE, describing=f"the frame {label!r} names")
    contains(label, "derived, not a camera frame", describing=label)
    contains(label, "camera_calibration.whiten", describing=label)
    contains(label, f"darker than luma {DARKER_THAN} inside the polygon {WITHIN}", describing=label)
    equal(
        hashlib.sha256(PLAIN_SOURCE.read_bytes()).hexdigest(),
        stands_for(CASE / SOURCE),
        describing=f"the plain copy {PLAIN_SOURCE.name} as the case's {SOURCE}",
    )
    out = tmp_path / WHITE
    code = whiten.main(arguments(out))
    said = capsys.readouterr()
    equal(code, 0, describing=said.err)
    contains(said.out, f"wrote {out}", describing="what the command said")
    equal(
        hashlib.sha256(out.read_bytes()).hexdigest(),
        stands_for(CASE / WHITE),
        describing=f"the remade {WHITE} as the committed one",
    )


def test_the_strand_turns_light_and_keeps_its_edges_while_the_clip_is_left(
    tmp_path: Path,
) -> None:
    """The strand is lighter than it was and still darker than the sheet; the clip is left."""
    out = tmp_path / "white.jpg"
    equal(whiten.main(arguments(out)), 0, describing="the white frame")
    before, after = luma(PLAIN_SOURCE), luma(out)
    for x, y in ON_THE_STRAND:
        equal(bool(after[y, x] > before[y, x] + 50), True, describing=f"the strand at {x},{y}")
        sheet = int(after[y, x - 12 : x - 6].mean())
        equal(bool(after[y, x] < sheet - 5), True, describing=f"its shading at {x},{y}")
    for x, y in ON_THE_CLIP:
        equal(
            bool(abs(after[y, x] - before[y, x]) < 12),
            True,
            describing=f"the clip at {x},{y}, left as it was",
        )


@pytest.mark.parametrize(
    ("change", "why"),
    [
        ({"--darker-than": "0"}, "from 1 to 255"),
        ({"--darker-than": "256"}, "from 1 to 255"),
        ({"--darker-than": "dark"}, "from 1 to 255"),
        ({"--within": "1,2 3,4"}, "three or more"),
        ({"--out": "out.png"}, "is not a .jpg path"),
        ({"--darker-than": "1"}, "nothing would change"),
        ({"--frame": "not-an-image"}, "no image OpenCV reads"),
        ({"--frame": "missing"}, "no image OpenCV reads"),
    ],
)
def test_arguments_and_files_it_cannot_use_are_refused(
    change: dict[str, str], why: str, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    """Exit 2, naming what and why, and nothing written."""
    not_an_image = tmp_path / "not-an-image.jpg"
    not_an_image.write_bytes(b"these bytes are no image")
    stand_ins = {
        "not-an-image": str(not_an_image),
        "missing": str(tmp_path / "missing.jpg"),
        "out.png": str(tmp_path / "out.png"),
    }
    argv = arguments(tmp_path / "out.jpg")
    for option, value in change.items():
        argv[argv.index(option) + 1] = stand_ins.get(value, value)
    try:
        code = whiten.main(argv)
    except SystemExit as exited:
        code = exited.code
    equal(code, 2, describing=f"the exit for {change}")
    contains(capsys.readouterr().err, why, describing=f"the refusal of {change}")
    equal(list(tmp_path.glob("out.*")), [], describing="what was written")


def test_an_output_it_cannot_write_is_refused(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    """A directory that is not there is named, with the system's reason."""
    code = whiten.main(arguments(tmp_path / "absent" / "out.jpg"))
    equal(code, 2, describing="the exit")
    contains(capsys.readouterr().err, "absent", describing="the refusal")
