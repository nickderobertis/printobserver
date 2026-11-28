"""`plate-refit`, driven as a client's calibration run drives it, over the 27 Nov plate frames.

The plate's frames and slice under `tests/real-prints/cameras/core-one-2026-11-27-plate/`
are Git LFS objects no test reads; `fixtures/core-one-2026-11-27-plate/` holds plain
copies of the same bytes, with the `FRAMES.json` the README describes. Every run is
the real `python -m camera_calibration plate-refit` command, started from the
calibration deployed for that camera, `core-one-2026-11-27.json`.

**What a refit is held to, and why not the 11 x 11 bed grid.** The reference is
the deployed calibration, and it is not exact: against its own committed marks it
reads 3.9 px RMS, 9.2 px at the 95th percentile, and it draws the plate's left
edge bar 9-10 px off its print and its front-right corner 5-8 px off. A grid
extrapolated to the bed's left edge, beyond every mark, measures which marks a fit
trusts there rather than whether it placed them well: a refit that draws the plate
better disagrees with the reference there by 14 px. So the refit is compared with
the reference where the frames constrain both, at the plate's planned mark points,
within that measured error plus a margin: `REFERENCE_MAX_PX` at any point and
`REFERENCE_RMS_PX` over all. Neither oracle reads the marks `plate-refit` placed
or the RMS it reports.
"""

from __future__ import annotations

import base64
import json
import os
import shutil
import subprocess
import sys
import tomllib
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Any

import cv2
import jsonschema
import numpy as np
import pytest
from camera_calibration import calibration, gcode, placement, plate
from camera_calibration.marks import load
from camera_calibration.model import Camera

TOOL = Path(__file__).resolve().parents[1]
ROOT = TOOL.parents[1]
REFERENCE = ROOT / "tests" / "real-prints" / "cameras" / "core-one-2026-11-27.json"
PLATE_FRAMES = TOOL / "tests" / "fixtures" / "core-one-2026-11-27-plate"
SLICE = PLATE_FRAMES / "calibration-plate-250x220.gcode"
SCHEMA = ROOT / "schemas" / "printobserver-panels" / "camera-calibration.json"
SERVICE_CONFIG = ROOT / "tests" / "real-prints" / "service-config.toml"
README = TOOL / "README.md"
BED_MM = "250x220"

REFERENCE_MAX_PX = 12.0
"""How far a refit may project any planned mark point from the reference: the
reference's own 9.2 px 95th-percentile error plus a margin."""

REFERENCE_RMS_PX = 6.0
"""How far a refit's projections of the planned mark points may lie from the
reference's, RMS: the reference's own 3.9 px RMS error plus a margin. A camera move
left unrecovered, as the moved copies' 40 px and 1 degree, lands tens of pixels off."""

MOVE_PX = (40.0, 0.0)
"""The moved copies' shift, in pixels."""

MOVE_DEG = 1.0
"""The moved copies' rotation about the frame's centre, in degrees."""

REFUSED = 1
INVOCATION = 2

PLAIN = {**os.environ, "NO_COLOR": "1"}
"""The environment the command runs in: Python 3.14's argparse colours its help and its
errors when a runner forces colour, which splits every option's text with escape codes."""


class expect:  # noqa: N801 - read as `expect.equal(...)`, the vocabulary of this repository's own suites
    """A few assertions raising `AssertionError` directly, as `assert` would under `-O` not."""

    @staticmethod
    def truth(condition: object, *, describing: str) -> None:
        """Fail unless a condition holds."""
        if not condition:
            raise AssertionError(describing)

    @staticmethod
    def equal(actual: object, expected: object, *, describing: str) -> None:
        """Fail unless two values are equal."""
        if actual != expected:
            message = f"{describing}: {actual!r} is not {expected!r}"
            raise AssertionError(message)

    @staticmethod
    def contains(whole: str, part: str, *, describing: str) -> None:
        """Fail unless text carries a part."""
        if part not in whole:
            message = f"{describing} does not say {part!r}: {whole!r}"
            raise AssertionError(message)


def _snapshot_url() -> str:
    with SERVICE_CONFIG.open("rb") as handle:
        return tomllib.load(handle)["camera"]["snapshot_url"]


def _frames() -> list[dict[str, Any]]:
    """`FRAMES.json`'s entries: each frame's file and the height the printer read back."""
    return json.loads((PLATE_FRAMES / "frames.json").read_text(encoding="utf-8"))["frames"]


def _camera_of(calibration: dict[str, Any]) -> Camera:
    lens, pose = calibration["intrinsics"], calibration["bed_pose"]
    return Camera(
        lens["fx"],
        lens["fy"],
        lens["cx"],
        lens["cy"],
        lens["k"][0],
        np.array(pose["rotation_rodrigues"]),
        np.array(pose["translation_mm"]),
    )


def _reference() -> Camera:
    return _camera_of(json.loads(REFERENCE.read_text(encoding="utf-8")))


def _run(
    directory: Path, frames_json: Path, *omit: str, **replacing: str
) -> subprocess.CompletedProcess[str]:
    """One run of `plate-refit`, writing into `directory`.

    Each option in `omit` is left out, and each in `replacing`, spelled with
    underscores, takes the value given there.
    """
    options = {
        "--frames": str(frames_json),
        "--gcode": str(SLICE),
        "--start": str(REFERENCE),
        "--bed-mm": BED_MM,
        "--snapshot-url": _snapshot_url(),
        "--calibrated-at": "2026-11-28",
        "--out": str(directory / "OUT.json"),
        "--marks-out": str(directory / "MARKS.json"),
        "--verification-image": str(directory / "CHECK.jpg"),
        "--report": str(directory / "REPORT.json"),
    }
    options.update({f"--{key.replace('_', '-')}": value for key, value in replacing.items()})
    arguments = [part for key, value in options.items() if key not in omit for part in (key, value)]
    return subprocess.run(  # noqa: S603 - this interpreter, running this tool, with no shell
        [sys.executable, "-m", "camera_calibration", "plate-refit", *arguments],
        cwd=TOOL,
        env=PLAIN,
        capture_output=True,
        text=True,
        check=False,
    )


def _move() -> np.ndarray:
    """The moved copies' affine (2, 3): `MOVE_DEG` about the frame's centre, then `MOVE_PX`."""
    motion = np.asarray(cv2.getRotationMatrix2D((960.0, 540.0), MOVE_DEG, 1.0), float)
    motion[:, 2] += np.array(MOVE_PX)
    return motion


def _frame_image(entry: dict[str, Any]) -> np.ndarray:
    image = cv2.imread(str(PLATE_FRAMES / entry["frame"]), cv2.IMREAD_COLOR)
    if image is None:
        message = f"{entry['frame']} is no image OpenCV reads"
        raise AssertionError(message)
    return np.asarray(image, np.uint8)


def _moved_frames(directory: Path) -> Path:
    """Copies of the plate's frames as a camera moved by `_move` sees them, and FRAMES.json."""
    motion = _move()
    entries = []
    for entry in _frames():
        image = _frame_image(entry)
        moved = cv2.warpAffine(
            image, motion, (image.shape[1], image.shape[0]), borderMode=cv2.BORDER_REPLICATE
        )
        name = Path(entry["frame"]).with_suffix(".png").name
        cv2.imwrite(str(directory / name), moved)
        entries.append({"frame": name, "zc_mm": entry["zc_mm"]})
    path = directory / "frames.json"
    path.write_text(json.dumps({"frames": entries}), encoding="utf-8")
    return path


def _without_front_left_corner(directory: Path) -> Path:
    """Copies of the plate's frames with the front-left corner mark painted out of each."""
    reference = _reference()
    corner = next(m for m in plate.marks(plate.Bed(250.0, 220.0)) if m.name == "front-left corner")
    entries = []
    for entry in _frames():
        image = _frame_image(entry)
        ring = np.array([[x, y, plate.LAYER_MM - entry["zc_mm"]] for x, y in corner.outline])
        mask = np.zeros(image.shape[:2], np.uint8)
        cv2.fillPoly(mask, [np.round(reference.project(ring)).astype(np.int32)], 255)
        mask = cv2.dilate(mask, np.ones((31, 31), np.uint8))
        cv2.imwrite(str(directory / entry["frame"]), cv2.inpaint(image, mask, 9, cv2.INPAINT_TELEA))
        entries.append(entry)
    path = directory / "frames.json"
    path.write_text(json.dumps({"frames": entries}), encoding="utf-8")
    return path


def _hidden_landmarks(directory: Path) -> Path:
    """The reference with every landmark's patch replaced by noise no frame shows."""
    calibration = json.loads(REFERENCE.read_text(encoding="utf-8"))
    generator = np.random.default_rng(7)
    for landmark in calibration["landmarks"]:
        noise = generator.integers(0, 256, (48, 48), dtype=np.uint8)
        landmark["patch_png_base64"] = base64.b64encode(
            cv2.imencode(".png", noise)[1].tobytes()
        ).decode("ascii")
    path = directory / "start.json"
    path.write_text(json.dumps(calibration), encoding="utf-8")
    return path


def _too_few_frames(directory: Path) -> Path:
    """FRAMES.json naming four of the five frames: one fewer than the tool's least."""
    entries = _frames()[:4]
    for entry in entries:
        shutil.copy(PLATE_FRAMES / entry["frame"], directory / entry["frame"])
    path = directory / "frames.json"
    path.write_text(json.dumps({"frames": entries}), encoding="utf-8")
    return path


@pytest.fixture(scope="module")
def runs(
    tmp_path_factory: pytest.TempPathFactory,
) -> dict[str, tuple[Path, subprocess.CompletedProcess[str]]]:
    """Every run this module reads, side by side: each is a minute of fitting on its own."""
    plans = {
        "plate": lambda directory: PLATE_FRAMES / "frames.json",
        "moved": _moved_frames,
        "uncovered": _without_front_left_corner,
        "too-few": _too_few_frames,
        "hidden": lambda directory: PLATE_FRAMES / "frames.json",
        "rerun": lambda directory: PLATE_FRAMES / "frames.json",
    }
    directories = {name: tmp_path_factory.mktemp(name) for name in plans}
    frames = {name: plan(directories[name]) for name, plan in plans.items()}
    starts = {"hidden": {"start": str(_hidden_landmarks(directories["hidden"]))}}
    with ThreadPoolExecutor(len(plans)) as pool:
        done = {
            name: pool.submit(_run, directories[name], frames[name], **starts.get(name, {}))
            for name in plans
            if name != "rerun"
        }
        done["rerun"] = pool.submit(_rerun, directories["rerun"])
        return {name: (directories[name], future.result()) for name, future in done.items()}


RERUN_FIRST: dict[str, Any] = {}
"""What the rerun case's first, successful run left: its exit status and its outputs."""


def _rerun(directory: Path) -> subprocess.CompletedProcess[str]:
    """A successful refit into `directory`, then one over too few frames into the same paths.

    The first run's exit status and outputs are kept in `RERUN_FIRST`; the second is returned.
    """
    first = _run(directory, PLATE_FRAMES / "frames.json")
    RERUN_FIRST["returncode"] = first.returncode
    RERUN_FIRST.update(
        {
            name: (directory / name).read_text(encoding="utf-8")
            for name in ("MARKS.json", "REPORT.json")
        }
    )
    RERUN_FIRST["calibration"] = (directory / "OUT.json").is_file()
    inputs = directory / "inputs"
    inputs.mkdir()
    return _run(directory, _too_few_frames(inputs))


def _planned_mark_points(zc_mm: float) -> np.ndarray:
    """The plate's planned outer walls, read from its slice: each segment's middle (N, 3).

    Each lies at the frame's world height, with the bed lowered `zc_mm`.
    """
    layers = gcode.parse(SLICE)
    first = next(layer for layer in layers if layer.outer)
    walls = np.asarray(first.outer, float)
    middles = (walls[:, :2] + walls[:, 2:]) / 2
    return np.column_stack([middles, np.full(len(middles), first.z - zc_mm)])


def _in_frame(px: np.ndarray) -> np.ndarray:
    return (
        ~np.isnan(px).any(axis=1)
        & (px[:, 0] >= 0)
        & (px[:, 0] < 1920)
        & (px[:, 1] >= 0)
        & (px[:, 1] < 1080)
    )


def _apart(fitted: Camera, motion: np.ndarray | None) -> np.ndarray:
    """How far `fitted` projects each planned mark point from where the reference does.

    On every frame, with the reference's projection carried by `motion` (none: unmoved).
    """
    reference = _reference()
    out = []
    for entry in _frames():
        points = _planned_mark_points(entry["zc_mm"])
        truth = reference.project(points)
        if motion is not None:
            truth = truth @ motion[:, :2].T + motion[:, 2]
        seen = _in_frame(reference.project(points)) & _in_frame(truth)
        out.append(np.linalg.norm(fitted.project(points[seen]) - truth[seen], axis=1))
    return np.concatenate(out)


def _written(directory: Path) -> Camera:
    calibration = json.loads((directory / "OUT.json").read_text(encoding="utf-8"))
    schema = json.loads(SCHEMA.read_text(encoding="utf-8"))
    jsonschema.validate(calibration, schema)
    expect.equal(calibration["schema_version"], 1, describing="the calibration's schema_version")
    return _camera_of(calibration)


def _rms(values: np.ndarray) -> float:
    return float(np.sqrt(np.mean(values**2)))


def test_the_plate_frames_refit_the_deployed_calibration(
    runs: dict[str, tuple[Path, subprocess.CompletedProcess[str]]],
) -> None:
    """The 27 Nov plate frames become a calibration drawing the plate where the reference does."""
    directory, run = runs["plate"]
    expect.equal(run.returncode, 0, describing=f"plate-refit's exit status ({run.stderr})")
    apart = _apart(_written(directory), None)
    expect.truth(
        float(apart.max()) <= REFERENCE_MAX_PX and _rms(apart) <= REFERENCE_RMS_PX,
        describing=(
            f"the refit projects the planned mark points up to {apart.max():.2f} px and "
            f"{_rms(apart):.2f} px RMS from the reference"
        ),
    )
    report = json.loads((directory / "REPORT.json").read_text(encoding="utf-8"))
    expect.truth(
        report["rms_reprojection_px"] <= 4.0,
        describing=f"the report's RMS, {report['rms_reprojection_px']}, is within the 4 px bound",
    )
    expect.equal(report["uncovered_cells"], [], describing="the cells the marks leave")
    marks = load(directory / "MARKS.json")
    expect.equal(
        sum(len(curve.px) for frame in marks.frames for curve in frame.curves),
        report["marks"],
        describing="the marks file's points against the report's count",
    )
    expect.truth((directory / "CHECK.jpg").stat().st_size > 0, describing="a verification image")


def test_a_refit_recovers_a_camera_that_moved(
    runs: dict[str, tuple[Path, subprocess.CompletedProcess[str]]],
) -> None:
    """Frames moved 40 px and turned 1 degree refit, from the stale calibration, as moved."""
    directory, run = runs["moved"]
    expect.equal(run.returncode, 0, describing=f"plate-refit's exit status ({run.stderr})")
    fitted = _written(directory)
    apart = _apart(fitted, _move())
    expect.truth(
        _rms(apart) <= REFERENCE_RMS_PX,
        describing=f"the refit lies {_rms(apart):.2f} px RMS from the moved mark points",
    )
    unmoved = _rms(_apart(fitted, None))
    expect.truth(
        unmoved > REFERENCE_RMS_PX,
        describing=f"the refit lies {unmoved:.2f} px RMS from the unmoved reference",
    )


@pytest.mark.parametrize(
    ("name", "sentence"),
    [
        ("uncovered", "the matched marks reach none of the front-left cell"),
        ("too-few", "on 4 frames"),
        ("hidden", "only 0 of the 4 chassis landmarks"),
    ],
)
def test_a_refit_a_check_refuses_writes_its_report_and_marks_but_no_calibration(
    runs: dict[str, tuple[Path, subprocess.CompletedProcess[str]]], name: str, sentence: str
) -> None:
    """A corner left uncovered, too few frames or no landmark found exits 1 saying what to do."""
    directory, run = runs[name]
    expect.equal(run.returncode, REFUSED, describing=f"plate-refit's exit status ({run.stderr})")
    expect.contains(run.stderr, sentence, describing="the refusal")
    expect.contains(run.stderr, "run it again", describing="the refusal")
    expect.equal(len(run.stderr.strip().splitlines()), 1, describing="the refusal's lines")
    report = json.loads((directory / "REPORT.json").read_text(encoding="utf-8"))
    expect.equal(set(report), set(_report_keys()), describing="the report's fields")
    expect.truth((directory / "MARKS.json").is_file(), describing="the marks were written")
    expect.truth(not (directory / "OUT.json").exists(), describing="no calibration was written")


def test_a_refusal_after_a_calibration_leaves_no_calibration_behind(
    runs: dict[str, tuple[Path, subprocess.CompletedProcess[str]]],
) -> None:
    """A refused run into the outputs of an earlier successful one removes its calibration.

    A client reading OUT.json after an exit 1 must not find the earlier run's calibration
    and take it for this run's; the marks and the report are this run's own.
    """
    directory, run = runs["rerun"]
    expect.equal(RERUN_FIRST["returncode"], 0, describing="the first run's exit status")
    expect.truth(RERUN_FIRST["calibration"], describing="the first run wrote a calibration")
    expect.equal(run.returncode, REFUSED, describing=f"the rerun's exit status ({run.stderr})")
    expect.contains(run.stderr, "on 4 frames", describing="the refusal")
    expect.contains(run.stderr, "run it again", describing="the refusal")
    expect.truth(not (directory / "OUT.json").exists(), describing="no calibration is left")
    expect.truth(not (directory / "CHECK.jpg").exists(), describing="no verification image")
    report = json.loads((directory / "REPORT.json").read_text(encoding="utf-8"))
    expect.equal(report["frames"], 4, describing="the rerun's report's frames")
    expect.equal(report["rms_reprojection_px"], None, describing="the rerun's report's RMS")
    expect.truth(
        (directory / "REPORT.json").read_text(encoding="utf-8") != RERUN_FIRST["REPORT.json"],
        describing="the report was rewritten",
    )
    marks = json.loads((directory / "MARKS.json").read_text(encoding="utf-8"))
    expect.equal(len(marks["frames"]), 4, describing="the rerun's marks' frames")
    expect.truth(
        (directory / "MARKS.json").read_text(encoding="utf-8") != RERUN_FIRST["MARKS.json"],
        describing="the marks were rewritten",
    )
    leftovers = [path.name for path in directory.iterdir() if path.name.endswith(".partial")]
    expect.equal(leftovers, [], describing="partial files left behind")


def test_an_invocation_missing_a_required_option_exits_2(tmp_path: Path) -> None:
    """Leaving out `--gcode` is a bad invocation: exit 2, naming it, and nothing written."""
    run = _run(tmp_path, PLATE_FRAMES / "frames.json", "--gcode")
    expect.equal(run.returncode, INVOCATION, describing="plate-refit's exit status")
    expect.contains(run.stderr, "--gcode", describing="the refusal")
    expect.equal(sorted(tmp_path.iterdir()), [], describing="what the run wrote")


def _not_json(directory: Path, _: Path) -> dict[str, str]:
    path = directory / "frames.json"
    path.write_text("{ not json", encoding="utf-8")
    return {"frames": str(path)}


def _a_missing_frame(directory: Path, _: Path) -> dict[str, str]:
    path = directory / "frames.json"
    path.write_text(json.dumps({"frames": [{"frame": "gone.jpg", "zc_mm": 0.0}]}), encoding="utf-8")
    return {"frames": str(path)}


def _no_slice(directory: Path, _: Path) -> dict[str, str]:
    path = directory / "plate.gcode"
    path.write_text("G28\nG1 X10 Y10\n", encoding="utf-8")
    return {"gcode": str(path)}


def _a_start_without_landmarks(directory: Path, _: Path) -> dict[str, str]:
    calibration = json.loads(REFERENCE.read_text(encoding="utf-8"))
    del calibration["landmarks"]
    path = directory / "start.json"
    path.write_text(json.dumps(calibration), encoding="utf-8")
    return {"start": str(path)}


def _an_output_directory(_: Path, out: Path) -> dict[str, str]:
    (out / "OUT.json").mkdir()
    return {}


@pytest.mark.parametrize(
    ("invocation", "refusal"),
    [
        (lambda _, __: {"snapshot_url": "ftp://camera"}, "is not an http(s) address"),
        (lambda _, out: {"report": str(out / "OUT.json")}, "--out and --report name one file"),
        (_an_output_directory, "is not a file this tool may replace"),
        (lambda _, out: {"verification_image": str(out / "CHECK.png")}, "not a .jpg"),
        (lambda _, out: {"out": str(out / "absent" / "OUT.json")}, "is not a directory"),
        (_not_json, "frames.json"),
        (_a_missing_frame, "which is not a file"),
        (_no_slice, "marks no layer"),
        (_a_start_without_landmarks, "carries no landmarks this tool reads"),
    ],
)
def test_an_invocation_it_cannot_run_exits_2_writing_nothing(
    tmp_path: Path, invocation: Callable[[Path, Path], dict[str, str]], refusal: str
) -> None:
    """An option, a frames file, a slice or a start it cannot use: exit 2 and no output."""
    inputs = tmp_path / "inputs"
    inputs.mkdir()
    outputs = tmp_path / "outputs"
    outputs.mkdir()
    run = _run(outputs, PLATE_FRAMES / "frames.json", **invocation(inputs, outputs))
    expect.equal(run.returncode, INVOCATION, describing=f"plate-refit's exit status ({run.stderr})")
    expect.contains(run.stderr, refusal, describing="the refusal")
    expect.equal(
        sorted(path for path in outputs.iterdir() if path.is_file()),
        [],
        describing="what the run wrote",
    )


def _inputs(directory: Path) -> Path:
    """A copy of the plate's frames, slice, FRAMES.json and start, for outputs to alias."""
    shutil.copytree(PLATE_FRAMES, directory)
    shutil.copy(REFERENCE, directory / "start.json")
    return directory


@pytest.mark.parametrize(
    ("option", "input_name"),
    [
        ("out", "start.json"),
        ("report", "frames.json"),
        ("marks_out", "calibration-plate-250x220.gcode"),
        ("verification_image", "frame-z30.00.jpg"),
    ],
)
def test_an_output_naming_an_input_is_refused_before_anything_is_touched(
    tmp_path: Path, option: str, input_name: str
) -> None:
    """An output aliasing the start, FRAMES.json, the slice or a frame exits 2, inputs intact."""
    inputs = _inputs(tmp_path / "inputs")
    before = {path.name: path.read_bytes() for path in inputs.iterdir()}
    outputs = tmp_path / "outputs"
    outputs.mkdir()
    run = _run(
        outputs,
        inputs / "frames.json",
        start=str(inputs / "start.json"),
        gcode=str(inputs / "calibration-plate-250x220.gcode"),
        **{option: str(inputs / input_name)},
    )
    expect.equal(run.returncode, INVOCATION, describing=f"plate-refit's exit status ({run.stderr})")
    expect.contains(run.stderr, "is the run's input", describing="the refusal")
    after = {path.name: path.read_bytes() for path in inputs.iterdir()}
    expect.truth(before == after, describing="every input is as it was")
    expect.equal(sorted(outputs.iterdir()), [], describing="what the run wrote")


def test_an_output_linked_to_an_input_under_another_name_is_refused(tmp_path: Path) -> None:
    """A second name for the start, a hard link, is the start: exit 2, the start intact."""
    inputs = _inputs(tmp_path / "inputs")
    original = (inputs / "start.json").read_bytes()
    outputs = tmp_path / "outputs"
    outputs.mkdir()
    (outputs / "OUT.json").hardlink_to(inputs / "start.json")
    run = _run(outputs, inputs / "frames.json", start=str(inputs / "start.json"))
    expect.equal(run.returncode, INVOCATION, describing=f"plate-refit's exit status ({run.stderr})")
    expect.contains(run.stderr, "is the run's input --start", describing="the refusal")
    expect.equal((inputs / "start.json").read_bytes(), original, describing="the start")


def _readme_block(phrase: str) -> str:
    """The README's fenced block holding `phrase`, or the first one after it."""
    text = README.read_text(encoding="utf-8")
    at = text.index(phrase)
    fences = [index for index in range(len(text)) if text.startswith("```", index)]
    before = [index for index in fences if index < at]
    start = before[-1] if len(before) % 2 else next(index for index in fences if index > at)
    end = next(index for index in fences if index > start)
    return text[text.index("\n", start) + 1 : end]


def _report_keys() -> list[str]:
    block = _readme_block("`REPORT.json`")
    return list(json.loads(block[block.index("{") :]))


def test_the_readme_states_the_contract_the_command_keeps(
    runs: dict[str, tuple[Path, subprocess.CompletedProcess[str]]],
) -> None:
    """The README states the options `plate-refit` takes and the REPORT.json fields it writes."""
    command = _readme_block("plate-refit --frames")
    words = command.split()
    stated = {word for word in words[words.index("plate-refit") :] if word.startswith("--")}
    accepted = subprocess.run(
        [sys.executable, "-m", "camera_calibration", "plate-refit", "--help"],
        cwd=TOOL,
        env=PLAIN,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    taken = {word.rstrip(",") for word in accepted.split() if word.startswith("--")} - {"--help"}
    expect.equal(stated, taken, describing="the README's options against plate-refit's")
    directory, _ = runs["plate"]
    report = json.loads((directory / "REPORT.json").read_text(encoding="utf-8"))
    expect.equal(list(report), _report_keys(), describing="the README's REPORT.json fields")


def test_landmarks_are_found_as_the_drift_check_finds_them() -> None:
    """The landmark search's radius and hidden score are the server's drift check's own."""
    drift = (ROOT / "crates" / "printobserver-panels" / "src" / "drift.rs").read_text(
        encoding="utf-8"
    )
    expect.contains(
        drift,
        f"pub const HIDDEN_BELOW: f32 = {placement.HIDDEN_BELOW};",
        describing="drift.rs",
    )
    expect.contains(
        drift,
        f"pub const VIEW_SEARCH_RADIUS_PX: u32 = {calibration.SEARCH_RADIUS_PX};",
        describing="drift.rs",
    )
