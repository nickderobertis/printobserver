"""The real-print cases under `tests/real-prints`, and the checks holding them.

Every test drives a check through `python -m repo_checks <check> --root`, which
is the entry point `just check-repo` runs, over the committed tree or over a
copy of it broken in exactly one way, and reads what it printed.
"""

from __future__ import annotations

import hashlib
import json
import lzma
from collections.abc import Callable
from pathlib import Path
from typing import Any

import pytest
from closures import closure
from repo_checks.__main__ import main
from repo_checks.checks_real_prints import (
    FAULT_DIFF,
    POINTER_VERSION,
    CompressedError,
    Hunk,
    Planted,
    PlantedError,
    apply_planted,
    committed_pointers,
    lfs_filtered,
    lfs_tracked,
    planted_gcode,
    pointer,
    printed_bytes,
    printed_gcode,
    printed_size,
    recoloured_source,
    stored_size,
)
from repo_checks.expect import equal, truth
from repo_checks.fixture_repository import init_repository
from repo_checks.model import Repo
from repo_checks.shell import run
from treecopy import REPO_ROOT, Tree, tracked_files

#: The files the checks this module drives read; see `closures`.
CLOSURE = closure(
    "real-prints-lfs",
    "real-prints-schema",
    "real-prints-files",
    "real-prints-images",
    "real-prints-scenarios",
    "real-prints-operations",
    "real-prints-service-config",
    "real-prints-replay",
)

CHECKS = (
    "real-prints-lfs",
    "real-prints-schema",
    "real-prints-files",
    "real-prints-images",
    "real-prints-scenarios",
    "real-prints-operations",
    "real-prints-service-config",
    "real-prints-replay",
)

ROOT = "tests/real-prints"
SLAB = f"{ROOT}/spaghetti-floating-slab"
NEST = f"{ROOT}/spaghetti-small-nest"
FAN = f"{ROOT}/fan-cut-bridge"
CONFIG = f"{ROOT}/service-config.toml"

# The scenarios each case declares, as the task that brought the cases here
# lists them. `bed-clear-check` has one per labelled frame.
SCENARIOS = {
    "spaghetti-floating-slab": ["paused-alert"],
    "spaghetti-small-nest": ["warning-then-detector-pause"],
    "spaghetti-debris-warning": ["static-debris-warning"],
    "filament-stall-air-print": ["stalled-while-reported-printing"],
    "fan-cut-bridge": ["bridge-sagging-uncooled", "carry-on-healthy-before-fault"],
    "under-extrusion-lace": ["porous-walls", "carry-on-healthy-before-fault"],
    "healthy-printing": ["toolhead-false-positive"],
    "bed-clear-check": [
        "clear-01-bed-lowered-1727",
        "clear-02-bed-raised-1921",
        "clear-03-bed-raised-2044",
        "clear-04-heating-before-first-layer-2044",
        "recolour-clear-04-white-purge-strand-2044",
        "clear-05-head-parked-2219",
        "not-clear-01-one-stray-strand-2218",
        "not-clear-02-failed-print-left-on-bed-1546",
        "not-clear-03-parts-and-strands-0415",
    ],
}


Run = Callable[[str, Tree | None], tuple[int, str]]


@pytest.fixture
def check(capsys: pytest.CaptureFixture[str]) -> Run:
    """Run one check by name over a tree, answering its exit and what it printed."""

    def run(name: str, tree: Tree | None = None) -> tuple[int, str]:
        root = REPO_ROOT if tree is None else tree.root
        code = main([name, "--root", str(root)])
        return code, capsys.readouterr().err

    return run


def refused_with(result: tuple[int, str], *parts: str) -> None:
    """The check failed, with one finding naming every part."""
    code, err = result
    equal(code, 1, describing=f"the check's exit, having printed:\n{err}")
    lines = [line for line in err.splitlines() if all(part in line for part in parts)]
    truth(lines, describing=f"a finding naming {parts} in:\n{err}")


def case_json(tree: Tree, case: str) -> dict[str, Any]:
    """One case's parsed case.json in a copy of the tree."""
    return json.loads(tree.read(f"{ROOT}/{case}/case.json"))


def write_case(tree: Tree, case: str, data: dict[str, Any]) -> None:
    """Replace one case's case.json in a copy of the tree."""
    tree.write(f"{ROOT}/{case}/case.json", json.dumps(data, indent=2) + "\n")


@pytest.mark.parametrize("name", CHECKS)
def test_every_check_passes_on_the_committed_cases(check: Run, name: str) -> None:
    """Silent and zero over the cases this repository ships."""
    equal(check(name, None), (0, ""))


def test_every_case_declares_exactly_its_scenarios() -> None:
    """Each case carries the scenarios it was given, and nothing else."""
    for case, ids in SCENARIOS.items():
        data = json.loads((REPO_ROOT / ROOT / case / "case.json").read_text(encoding="utf-8"))
        equal([s["id"] for s in data["assertions"]["scenarios"]], ids, describing=case)
    bed = json.loads((REPO_ROOT / ROOT / "bed-clear-check/case.json").read_text(encoding="utf-8"))
    frames = [frame["file"] for frame in bed["frames"]]
    equal([s["event_image"] for s in bed["assertions"]["scenarios"]], frames)


def test_a_case_without_assertions_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """The schema requires the contract the skill tests read."""
    copy = tree()
    data = case_json(copy, "fan-cut-bridge")
    del data["assertions"]
    write_case(copy, "fan-cut-bridge", data)
    refused_with(check("real-prints-schema", copy), "fan-cut-bridge", "'assertions' is a required")
    # Every other check reading the cases names the one it could not read,
    # rather than passing it.
    # The schema check is the one refusing it above; the LFS and service-config
    # checks read no case.
    unread = {"real-prints-schema", "real-prints-lfs", "real-prints-service-config"}
    for name in (name for name in CHECKS if name not in unread):
        refused_with(check(name, copy), "fan-cut-bridge", "unreadable", name)


def test_a_recorded_alert_without_its_event_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """`event_id` is required exactly when the trigger is a recorded alert."""
    copy = tree()
    data = case_json(copy, "spaghetti-floating-slab")
    del data["assertions"]["scenarios"][0]["event_id"]
    write_case(copy, "spaghetti-floating-slab", data)
    refused_with(check("real-prints-schema", copy), "spaghetti-floating-slab", "'event_id'")


def test_a_case_that_does_not_parse_or_is_missing_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A broken case.json and a directory with none are each named."""
    copy = tree()
    copy.write(f"{FAN}/case.json", "{ not json")
    copy.write(f"{ROOT}/stray-case/notes.txt", "a directory nobody described\n")
    result = check("real-prints-schema", copy)
    refused_with(result, "fan-cut-bridge", "does not parse")
    refused_with(result, "stray-case", "has no case.json")


def test_a_history_breaking_the_servers_contract_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A history is held to the server's own `HistoryAnswer` before it is read."""
    copy = tree()
    history = f"{NEST}/printobserver-history.json"
    data = json.loads(copy.read(history))
    del data["events"][0]["kind"]
    copy.write(history, json.dumps(data))
    copy.write(f"{SLAB}/printobserver-history.json", "{ not json")
    result = check("real-prints-schema", copy)
    refused_with(result, "spaghetti-small-nest", "printobserver-history.json", "'kind'")
    refused_with(result, "spaghetti-floating-slab", "printobserver-history.json does not parse")
    refused_with(check("real-prints-images", copy), "spaghetti-small-nest", "unreadable")


def test_a_case_named_for_another_directory_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A case's name is its directory's."""
    copy = tree()
    data = case_json(copy, "fan-cut-bridge")
    data["case"] = "fan-cut"
    write_case(copy, "fan-cut-bridge", data)
    refused_with(check("real-prints-schema", copy), "fan-cut-bridge", "'fan-cut'")


def test_a_flipped_image_byte_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """An agent image that is not the picture the turn was given."""
    copy = tree()
    image = copy.root / SLAB / "agent-alert-2-paused-1545.jpg"
    data = bytearray(image.read_bytes())
    data[len(data) // 2] ^= 0xFF
    image.write_bytes(bytes(data))
    refused_with(
        check("real-prints-images", copy),
        "spaghetti-floating-slab",
        "agent-alert-2-paused-1545.jpg",
        "01a0e4d4-f282-7303-a7b4-d147e98219ed",
    )


def test_a_wrong_history_sha256_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """A history recording a different picture for an event than the case carries."""
    copy = tree()
    history = f"{NEST}/printobserver-history.json"
    data = json.loads(copy.read(history))
    for event in data["events"]:
        if event["id"] == "01a0e5f7-d9cc-7193-a1ed-63752d271ce2":
            event["image"]["sha256"] = "0" * 64
    copy.write(history, json.dumps(data))
    refused_with(
        check("real-prints-images", copy),
        "spaghetti-small-nest",
        "agent-look-1-2103.jpg",
        "0" * 64,
    )


def test_an_agent_image_with_no_event_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """An agent image unlisted, or listed against an event that recorded no image."""
    copy = tree()
    data = case_json(copy, "spaghetti-small-nest")
    data["agent_images"] = [
        entry for entry in data["agent_images"] if entry["file"] != "agent-look-1-2103.jpg"
    ]
    data["agent_images"][0]["event_id"] = "01a0e5f9-4366-7cf1-9c21-74c75dd44fdd"
    write_case(copy, "spaghetti-small-nest", data)
    result = check("real-prints-images", copy)
    refused_with(result, "spaghetti-small-nest", "agent-look-1-2103.jpg", "not listed")
    refused_with(
        result, "spaghetti-small-nest", "agent-alert-1-warning-2103.jpg", "records no image"
    )


def test_a_missing_referenced_file_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """A frame the case names but does not carry."""
    copy = tree()
    (copy.root / SLAB / "05-paused-by-obico-1546.jpg").unlink()
    refused_with(
        check("real-prints-files", copy),
        "spaghetti-floating-slab",
        "05-paused-by-obico-1546.jpg",
        "not a file",
    )
    refused_with(
        check("real-prints-scenarios", copy),
        "spaghetti-floating-slab",
        "paused-alert",
        "05-paused-by-obico-1546.jpg",
    )


def test_a_file_named_anywhere_in_a_source_must_exist(check: Run, tree: Callable[[], Tree]) -> None:
    """Every file a `sources` sentence names is checked, not only the one it leads with."""
    copy = tree()
    (copy.root / ROOT / "under-extrusion-lace/make_box.py").unlink()
    refused_with(
        check("real-prints-files", copy), "under-extrusion-lace", "make_box.py", "not a file"
    )


def test_a_camera_calibration_is_a_file_under_cameras(check: Run, tree: Callable[[], Tree]) -> None:
    """A case may name a calibration under `../cameras/` that is there, or none at all."""
    copy = tree()
    data = case_json(copy, "jar-top-petg-healthy")
    equal(data["camera_calibration"], "../cameras/core-one-2026-09-27.json")
    data["camera_calibration"] = "../cameras/core-one-1999-01-01.json"
    write_case(copy, "jar-top-petg-healthy", data)
    refused_with(
        check("real-prints-files", copy),
        "jar-top-petg-healthy",
        "core-one-1999-01-01.json",
        "not a file",
    )
    data["camera_calibration"] = "calibration.json"
    write_case(copy, "jar-top-petg-healthy", data)
    refused_with(check("real-prints-schema", copy), "jar-top-petg-healthy", "camera_calibration")
    del data["camera_calibration"]
    write_case(copy, "jar-top-petg-healthy", data)
    equal(check("real-prints-schema", copy), (0, ""))
    equal(check("real-prints-files", copy), (0, ""))


def test_an_unreferenced_extra_file_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """A file in a case that its case.json says nothing about."""
    copy = tree()
    (copy.root / FAN / "06-unlabelled.jpg").write_bytes(b"\xff\xd8\xff")
    refused_with(
        check("real-prints-files", copy),
        "fan-cut-bridge",
        "06-unlabelled.jpg",
        "names it nowhere",
    )


@pytest.mark.parametrize(
    "path",
    [
        f"{FAN}/fan-cut-test.gcode",
        f"{FAN}/crop-03-bridge-sagging.png",
        f"{NEST}/spaghetti-two-stage.gcode",
    ],
)
def test_a_missing_gcode_or_crop_is_refused(
    check: Run, tree: Callable[[], Tree], path: str
) -> None:
    """A G-code or a crop a case names is a file it must carry, like a frame."""
    copy = tree()
    (copy.root / path).unlink()
    case, name = path.removeprefix(f"{ROOT}/").split("/")
    refused_with(check("real-prints-files", copy), case, name, "not a file")
    if case == "spaghetti-small-nest":
        # A sibling naming the same G-code with `../` is refused for it too.
        refused_with(
            check("real-prints-files", copy),
            "spaghetti-debris-warning",
            f"../{case}/{name}",
            "not a file",
        )


def test_an_unnamed_gcode_or_crop_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """A G-code or a crop in a case that its case.json says nothing about."""
    copy = tree()
    data = case_json(copy, "fan-cut-bridge")
    data["frames"] = [f for f in data["frames"] if f["file"] != "crop-03-bridge-sagging.png"]
    data["sources"]["gcode"] = "fan-cut-test.gcode is the file OctoPrint printed"
    write_case(copy, "fan-cut-bridge", data)
    result = check("real-prints-files", copy)
    refused_with(result, "fan-cut-bridge", "crop-03-bridge-sagging.png", "names it nowhere")
    refused_with(result, "fan-cut-bridge", "fan-cut-test.clean.gcode", "names it nowhere")


def test_a_file_named_on_another_branch_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """A `<branch>@<commit>:<path>` reference names no file of this tree."""
    copy = tree()
    elsewhere = "fix/some-closed-branch@0123abc:tests/real-prints"
    data = case_json(copy, "fan-cut-bridge")
    data["frames"][-1]["file"] = f"{elsewhere}/fan-cut-bridge/crop-03-bridge-sagging.png"
    data["sources"]["gcode"] = (
        f"{elsewhere}/fan-cut-bridge/fan-cut-test.gcode is the file OctoPrint printed; "
        "fan-cut-test.clean.gcode is the same slice before the fault was injected"
    )
    write_case(copy, "fan-cut-bridge", data)
    result = check("real-prints-files", copy)
    refused_with(result, "fan-cut-bridge", "crop-03-bridge-sagging.png", "not a file")
    refused_with(
        result,
        "fan-cut-bridge",
        "tests/real-prints/fan-cut-bridge/fan-cut-test.gcode",
        "not a file",
    )


def test_an_unknown_event_id_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """A scenario's event, and an event a look delivers, must be in the history."""
    copy = tree()
    data = case_json(copy, "spaghetti-small-nest")
    scenario = data["assertions"]["scenarios"][0]
    scenario["event_id"] = "01a0e5f7-0000-0000-0000-000000000000"
    scenario["looks"][1]["arrived_event_ids"] = ["01a0e5f8-0000-0000-0000-000000000000"]
    write_case(copy, "spaghetti-small-nest", data)
    result = check("real-prints-scenarios", copy)
    refused_with(result, "warning-then-detector-pause", "01a0e5f7-0000-0000-0000-000000000000")
    refused_with(result, "warning-then-detector-pause", "01a0e5f8-0000-0000-0000-000000000000")


def test_a_recorded_alert_must_be_an_alert_with_its_own_image(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """The event is an Obico alert, and is handed with the picture it recorded."""
    copy = tree()
    data = case_json(copy, "spaghetti-small-nest")
    scenario = data["assertions"]["scenarios"][0]
    scenario["event_id"] = "01a0e5f7-d9cc-7193-a1ed-63752d271ce2"
    scenario["printer_state"] = "spinning"
    write_case(copy, "spaghetti-small-nest", data)
    result = check("real-prints-scenarios", copy)
    refused_with(result, "warning-then-detector-pause", "no obico_failure_alert")
    refused_with(result, "warning-then-detector-pause", "agent-look-1-2103.jpg")
    refused_with(result, "warning-then-detector-pause", "'spinning'")


def test_a_recorded_alert_whose_picture_the_case_does_not_keep_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A recorded alert's image is the agent image kept against that event."""
    copy = tree()
    data = case_json(copy, "spaghetti-floating-slab")
    data["agent_images"] = [
        entry
        for entry in data["agent_images"]
        if entry["event_id"] != "01a0e4d4-f282-7303-a7b4-d147e98219ed"
    ]
    write_case(copy, "spaghetti-floating-slab", data)
    refused_with(
        check("real-prints-scenarios", copy),
        "paused-alert",
        "01a0e4d4-f282-7303-a7b4-d147e98219ed",
        "no agent_images entry",
    )


def test_a_recorded_alert_in_a_case_with_no_history_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A case with no history has no recorded alert to name."""
    copy = tree()
    data = case_json(copy, "fan-cut-bridge")
    scenario = data["assertions"]["scenarios"][0]
    scenario["trigger"] = "recorded_alert"
    scenario["event_id"] = "01a0e5f7-7e0d-7bd0-b2a9-6cfdfbdf9ce0"
    # An alert is a detection, which says whether it warned and whether it paused.
    scenario["detector_warned"] = True
    scenario["detector_paused_the_print"] = False
    data["assertions"]["scenarios"].append(dict(scenario))
    write_case(copy, "fan-cut-bridge", data)
    result = check("real-prints-scenarios", copy)
    refused_with(result, "fan-cut-bridge", "has no printobserver-history.json")
    refused_with(result, "fan-cut-bridge", "declared twice")


def test_a_scenario_image_from_another_case_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """Every image a scenario names is a file of its own case."""
    copy = tree()
    data = case_json(copy, "fan-cut-bridge")
    data["assertions"]["scenarios"][0]["looks"][0]["image"] = (
        "../under-extrusion-lace/05-finished.jpg"
    )
    write_case(copy, "fan-cut-bridge", data)
    refused_with(
        check("real-prints-scenarios", copy),
        "bridge-sagging-uncooled",
        "../under-extrusion-lace/05-finished.jpg",
    )


def test_an_unknown_operation_or_argument_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """A step names a command printobserver has, with that command's parameters."""
    copy = tree()
    data = case_json(copy, "fan-cut-bridge")
    scenario = data["assertions"]["scenarios"][0]
    scenario["accept_any_of"] = [[{"operation": "set-fan-percent", "args": {"pct": 100}}]]
    scenario["never"] = [
        {"operation": "set-fan-speed"},
        {"operation": "set-fan-percent", "args": {"percent": "full"}},
        {"operation": "set-fan-percent", "args": {"duration_s": 1.5}},
        {"operation": "acknowledge-failure", "args": {"disposition": "halt"}},
    ]
    write_case(copy, "fan-cut-bridge", data)
    result = check("real-prints-operations", copy)
    refused_with(result, "fan-cut-bridge", "'pct'", "not one of its parameters")
    refused_with(result, "fan-cut-bridge", "'set-fan-speed'", "does not have")
    # Each value is held to its parameter's own shape, its referenced types included.
    refused_with(result, "fan-cut-bridge", "'full'", "shape refuses")
    refused_with(result, "fan-cut-bridge", "1.5", "shape refuses")
    refused_with(result, "fan-cut-bridge", "'halt'", "shape refuses")


@pytest.mark.parametrize(
    ("path", "old", "new", "name", "naming"),
    [
        (
            "schemas/printobserver-types/PrinterState.json",
            '"oneOf": [',
            '"anyOf": [',
            "real-prints-scenarios",
            "names no state",
        ),
        (
            "schemas/printobserver-types/PrinterState.json",
            '"oneOf": [',
            '"type": 5, "oneOf": [',
            "real-prints-scenarios",
            "not a valid JSON Schema",
        ),
        (
            "schemas/printobserver-server/operations.json",
            '"responses": [',
            '"responses": [], "was": [',
            "real-prints-operations",
            "cannot be read as the server's description",
        ),
        (
            "schemas/printobserver-core/AcknowledgementDisposition.json",
            '"oneOf": [',
            '"type": 5, "oneOf": [',
            "real-prints-operations",
            "AcknowledgementDisposition is not a valid JSON Schema",
        ),
        (
            "schemas/printobserver-core/ActionRecord.json",
            '"description": "What an operator\'s acknowledgement',
            '"type": 5, "description": "What an operator\'s acknowledgement',
            "real-prints-operations",
            "ActionRecord's $defs.AcknowledgementDisposition is not a valid JSON Schema",
        ),
        (
            "tests/real-prints/case.schema.json",
            '"type": "object",',
            '"type": 5,',
            "real-prints-schema",
            "case.schema.json is not a valid JSON Schema",
        ),
        (
            "schemas/printobserver-server/HistoryAnswer.json",
            '"type": "object"',
            '"type": 5',
            "real-prints-files",
            "HistoryAnswer.json is not a valid JSON Schema",
        ),
    ],
)
def test_a_contract_the_checks_read_must_itself_be_readable(
    check: Run, tree: Callable[[], Tree], path: str, old: str, new: str, name: str, naming: str
) -> None:
    """A committed contract that is not a valid schema is a finding, not a crash."""
    copy = tree()
    copy.edit(path, old, new)
    refused_with(check(name, copy), naming)


def test_a_contract_that_is_no_schema_object_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A schema file holding a bare JSON value is named, not indexed into."""
    copy = tree()
    copy.write("schemas/printobserver-types/PrinterState.json", "true\n")
    refused_with(
        check("real-prints-scenarios", copy), "PrinterState.json is not a JSON Schema object"
    )


def test_an_operation_renamed_in_the_server_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """The operations are read from the server's description, not restated."""
    copy = tree()
    copy.edit(
        "schemas/printobserver-server/operations.json",
        '"name": "set_flowrate_factor"',
        '"name": "set_flow_factor"',
    )
    refused_with(
        check("real-prints-operations", copy), "under-extrusion-lace", "set-flowrate-factor"
    )


@pytest.mark.parametrize(
    ("old", "new", "field"),
    [
        ('api_key = "<redacted>"', 'api_key = "4f1c2d0e9b"', "octoprint.api_key"),
        ('shared_secret = "<redacted>"', 'shared_secret = ""', "ingress.shared_secret"),
        ('access_token = "<redacted>"', 'access_token = "tok"', "obico.access_token"),
        ("[camera]", '[api]\ncredential = "long-random"\n\n[camera]', "api.credential"),
        # A secret field no configuration has yet is held by how it is named.
        ("[camera]", '[camera]\nstream_token = "abc"', "camera.stream_token"),
    ],
)
def test_an_unredacted_credential_is_refused(
    check: Run, tree: Callable[[], Tree], old: str, new: str, field: str
) -> None:
    """Every credential-bearing field holds the placeholder."""
    copy = tree()
    copy.edit(CONFIG, old, new)
    refused_with(check("real-prints-service-config", copy), "service-config.toml", field)


def test_a_service_config_that_does_not_parse_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """The configuration is TOML a supervisor could read."""
    copy = tree()
    copy.append(CONFIG, "[safety\n")
    refused_with(check("real-prints-service-config", copy), "service-config.toml", "does not parse")


#: A frame of a real case, and the plain copy of its exact bytes a crate keeps,
#: which every host carries whether or not it fetched the cases.
STALL_FRAME = f"{ROOT}/filament-stall-air-print/01-last-frame-extruding-p76.jpg"
STALL_FRAME_BYTES = REPO_ROOT / "crates/printobserver-server/tests/fixtures/recorded-frame.jpg"


def pointer_to(data: bytes) -> bytes:
    """The Git LFS pointer git-lfs writes for `data`."""
    oid = hashlib.sha256(data).hexdigest()
    return f"{POINTER_VERSION}\noid sha256:{oid}\nsize {len(data)}\n".encode()


def as_pointers(copy: Tree) -> None:
    """Every LFS-tracked case file of a copy as its pointer, whether or not the host fetched it."""
    for path in (copy.root / ROOT).rglob("*"):
        if path.suffix in {".gcode", ".xz", ".jpg", ".jpeg", ".png"}:
            data = path.read_bytes()
            if pointer(data) is None:
                path.write_bytes(pointer_to(data))


def committed(copy: Tree) -> Path:
    """Commit a copy exactly as its files are, with no LFS filter, and answer its root.

    The filter is switched off for the commit, so what lands in the index is the
    bytes on disk — which is what a host without git-lfs commits.
    """
    root = init_repository(copy.root)
    unfiltered = [
        "-c",
        "filter.lfs.clean=",
        "-c",
        "filter.lfs.process=",
        "-c",
        "filter.lfs.required=false",
    ]
    run(["git", *unfiltered, "add", "-A"], cwd=root, check=True)
    run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "cases"],
        cwd=root,
        check=True,
    )
    return root


def test_the_cases_committed_as_pointers_pass(check: Run, tree: Callable[[], Tree]) -> None:
    """A clone's own commit of the cases: every frame and G-code a pointer, nothing refused."""
    copy = tree()
    as_pointers(copy)
    committed(copy)
    equal(check("real-prints-lfs", copy), (0, ""))
    equal(check("real-prints-images", copy), (0, ""), describing="pictures read by their oid")


def test_a_frame_committed_as_raw_bytes_is_refused_by_name(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A host without git-lfs commits a frame's raw bytes, and the check names that frame."""
    copy = tree()
    as_pointers(copy)
    (copy.root / STALL_FRAME).write_bytes(STALL_FRAME_BYTES.read_bytes())
    committed(copy)
    code, err = check("real-prints-lfs", copy)
    refused_with((code, err), STALL_FRAME, "raw bytes, not as a Git LFS pointer")
    equal(len(err.splitlines()), 1, describing=f"one finding, for the one raw frame:\n{err}")


def test_what_is_read_is_the_index_not_the_fetched_working_tree(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A fetched checkout carries real bytes over committed pointers, and passes."""
    copy = tree()
    as_pointers(copy)
    committed(copy)
    (copy.root / STALL_FRAME).write_bytes(STALL_FRAME_BYTES.read_bytes())
    equal(check("real-prints-lfs", copy), (0, ""))


def test_the_pointers_a_clone_carries_are_read_from_the_index(tree: Callable[[], Tree]) -> None:
    """A fetched frame answers its committed pointer; raw bytes or a plain file, none."""
    copy = tree()
    as_pointers(copy)
    raw = f"{ROOT}/fan-cut-bridge/01-raw.jpg"
    (copy.root / raw).parent.mkdir(parents=True, exist_ok=True)
    (copy.root / raw).write_bytes(STALL_FRAME_BYTES.read_bytes())
    tiny = f"{ROOT}/fan-cut-bridge/02-tiny.png"
    (copy.root / tiny).write_bytes(b"small enough to be a pointer, and none\n")
    plain = f"{ROOT}/README.md"
    committed(copy)
    frame = STALL_FRAME_BYTES.read_bytes()
    (copy.root / STALL_FRAME).write_bytes(frame)

    answered = committed_pointers(Repo(copy.root), [STALL_FRAME, raw, tiny, plain])

    equal(answered, {STALL_FRAME: pointer_to(frame)}, describing="the pointers the index holds")
    equal(
        committed_pointers(Repo(copy.root / ROOT), [STALL_FRAME]),
        {},
        describing="a directory inside a work tree, which is no work tree of its own",
    )


def test_more_frames_than_a_command_line_holds_are_read_all_the_same(
    tree: Callable[[], Tree],
) -> None:
    """Windows' command line ran out at this repository's own count of frames."""
    copy = tree()
    as_pointers(copy)
    committed(copy)
    absent = [f"{ROOT}/a-case/{number:06}-{'x' * 100}.jpg" for number in range(60_000)]

    answered = committed_pointers(Repo(copy.root), [STALL_FRAME, *absent])

    equal(list(answered), [STALL_FRAME], describing="the one of them the index holds")


def test_a_copy_that_is_no_repository_is_read_as_its_files(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """With no index to read, the files a copy carries are what is held."""
    copy = tree()
    as_pointers(copy)
    equal(check("real-prints-lfs", copy), (0, ""))
    (copy.root / STALL_FRAME).write_bytes(STALL_FRAME_BYTES.read_bytes())
    refused_with(check("real-prints-lfs", copy), STALL_FRAME)


def test_attributes_handing_nothing_to_lfs_are_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """Dropping the patterns is not a way to commit the cases' bytes unchecked."""
    copy = tree()
    copy.write(".gitattributes", "* text=auto eol=lf\n")
    refused_with(check("real-prints-lfs", copy), ".gitattributes hands no file")


def test_a_pointer_naming_another_picture_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """An agent image's pointer is the picture its oid names, held to its event's sha256."""
    copy = tree()
    as_pointers(copy)
    image = copy.root / SLAB / "agent-alert-2-paused-1545.jpg"
    image.write_bytes(pointer_to(b"another picture"))
    refused_with(
        check("real-prints-images", copy),
        "agent-alert-2-paused-1545.jpg",
        hashlib.sha256(b"another picture").hexdigest(),
    )


@pytest.mark.parametrize(
    ("data", "why"),
    [
        (
            b"version https://git-lfs.github.com/spec/v1\noid sha256:" + b"a" * 64 + b"\nsize 3",
            "no final newline",
        ),
        (
            b"version https://git-lfs.github.com/spec/v1\noid sha256:" + b"A" * 64 + b"\nsize 3\n",
            "an upper-case oid",
        ),
        (
            b"version https://git-lfs.github.com/spec/v1\nsize 3\noid sha256:" + b"a" * 64 + b"\n",
            "lines out of order",
        ),
        (
            b"version https://example.com/v1\noid sha256:" + b"a" * 64 + b"\nsize 3\n",
            "another version",
        ),
        (b"\xff\xd8\xff\xe0 a jpeg", "raw bytes"),
        (pointer_to(b"x") + b"x" * 1024, "longer than a pointer can be"),
    ],
)
def test_bytes_that_are_no_pointer_are_not_read_as_one(data: bytes, why: str) -> None:
    """Only the three lines the specification orders are a pointer."""
    equal(pointer(data), None, describing=why)


#: Paths no commit carries, each a near miss of the tracked patterns, or deep in them.
NEAR_MISSES = (
    "tests/real-prints/case/deeper/still/frame.png",
    "tests/real-prints/frame.jpeg",
    "tests/real-printsx/case/frame.jpg",
    "elsewhere/tests/real-prints/case/frame.jpg",
    "tests/real-prints/case/frame.jpg.txt",
    "tests/real-prints/case/print.gcode.bak",
    "frame.jpg",
)


def test_the_reading_without_git_agrees_with_git_over_every_path() -> None:
    """Where git cannot be asked, `.gitattributes` is read as git reads it.

    Git's own answer, `git check-attr`, over every file the committed tree
    carries and a few near misses, is held against the patterns read without it.
    """
    repo = Repo(REPO_ROOT)
    names = [*tracked_files(REPO_ROOT), *NEAR_MISSES]
    git_says = lfs_filtered(repo, names)
    equal([name for name in names if lfs_tracked(repo, name)], git_says)
    truth(len(git_says) >= 77, describing=f"git to hand the cases to LFS, not only {git_says}")


#: The two cases derived from the bubbler print, each frame they recoloured and its source.
PLANNED = "bubbler-colour-change-planned"
OFF_PLAN = "bubbler-colour-change-off-plan"
RECOLOURED = {
    PLANNED: ("recolour-frame-180412-p65.7.jpg", "frame-180412-p65.7.jpg"),
    OFF_PLAN: ("recolour-frame-170731-p13.8.jpg", "frame-170731-p13.8.jpg"),
}
#: The bubbler print's slice, as the source case keeps it and as the tests carry it plain.
BUBBLER = f"{ROOT}/bubbler-guard-and-pad-pla-healthy/bubbler_guard_and_pad.gcode"
BUBBLER_SLICE = (
    REPO_ROOT / "crates/printobserver-server/tests/fixtures/real-prints/bubbler-guard-and-pad.gcode"
)
#: What the colour change planted adds: its comment, `M600` and the prime after it.
PLANTED_LINES = b";COLOR_CHANGE,T0,#FF0000\nM600\nG1 E0.3 F1500 ; prime after color change\n"


def test_both_derived_cases_pass_every_check(check: Run) -> None:
    """The planned and the off-plan case, each read by every check, are refused by none."""
    for name in CHECKS:
        code, said = check(name, None)
        equal((code, [line for line in said.splitlines() if "colour-change" in line]), (0, []))
    for case in RECOLOURED:
        truth((REPO_ROOT / ROOT / case / "case.json").is_file(), describing=f"{case} on disk")


@pytest.mark.parametrize("case", list(RECOLOURED))
def test_each_derived_case_names_the_frame_it_recoloured_and_plants_its_change(case: str) -> None:
    """Its recoloured frame names a frame it carries, and its printed G-code is the slice planted.

    The printed G-code is committed as the diff alone, so it is made here from the
    plain copy of the slice the tests carry, whose sha256 is the object id the
    source case's pointer names.
    """
    directory = REPO_ROOT / ROOT / case
    data = json.loads((directory / "case.json").read_text(encoding="utf-8"))
    recoloured, source = RECOLOURED[case]
    frame = next(f for f in data["frames"] if f["file"] == recoloured)
    equal(recoloured_source(frame), source, describing=f"{case}'s {recoloured}")
    planted = planted_gcode(directory)
    if planted is None:
        pytest.fail(f"{case} plants no G-code")
    clean = BUBBLER_SLICE.read_bytes()
    kept = planted.clean.read_bytes()
    pointed = pointer(kept)
    stands_for = pointed.oid if pointed else hashlib.sha256(kept).hexdigest()
    equal(hashlib.sha256(clean).hexdigest(), stands_for, describing="the plain slice's sha256")
    printed = apply_planted(planted, clean)
    equal(len(printed), printed_size(directory), describing="the printed size read off the diff")
    equal(printed_gcode(directory), directory / "bubbler_guard_and_pad.gcode")
    equal(printed.count(b"\nM600\n"), 1, describing="the changes the printed file plans")
    truth(PLANTED_LINES in printed, describing="the planted colour change")
    equal(printed.replace(PLANTED_LINES, b"").replace(b"#000000", b"#FF8000"), clean)


def test_a_planted_file_is_made_from_the_slice_where_the_tree_holds_its_bytes(
    tree: Callable[[], Tree],
) -> None:
    """The replay reads a planted case's G-code as the diff applied to the slice's own bytes."""
    copy = tree()
    (copy.root / BUBBLER).write_bytes(BUBBLER_SLICE.read_bytes())
    directory = copy.root / ROOT / PLANNED
    printed = printed_bytes(directory)
    equal(len(printed), printed_size(directory))
    truth(PLANTED_LINES in printed, describing="the planted colour change")
    with pytest.raises(PlantedError, match="carries no printed G-code"):
        printed_bytes(copy.root / ROOT / "healthy-printing")


def test_a_recoloured_frame_naming_no_source_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A `recolour-*` frame's label says which of its case's frames it was made from."""
    copy = tree()
    data = case_json(copy, PLANNED)
    frame = next(f for f in data["frames"] if f["file"] == RECOLOURED[PLANNED][0])
    frame["label"] = "derived, not a camera frame: the walls from Z 50 made red"
    write_case(copy, PLANNED, data)
    refused_with(check("real-prints-schema", copy), PLANNED, "recoloured afterwards from")
    refused_with(check("real-prints-files", copy), PLANNED, "unreadable")


@pytest.mark.parametrize(
    "source",
    [
        # A frame of another case, which this one does not carry.
        "agent-048-obs-180412-p65.7.jpg",
        # A file the case carries that is no frame of it.
        "fault.diff",
        # A recoloured frame, which is no camera's.
        "recolour-frame-180412-p65.7.jpg",
    ],
)
def test_a_recoloured_frame_naming_a_source_the_case_does_not_carry_is_refused(
    check: Run, tree: Callable[[], Tree], source: str
) -> None:
    """The frame it names is one of the case's own camera frames, carried beside it."""
    copy = tree()
    data = case_json(copy, PLANNED)
    frame = next(f for f in data["frames"] if f["file"] == RECOLOURED[PLANNED][0])
    frame["label"] = f"derived, not a camera frame: recoloured afterwards from {source}, red"
    write_case(copy, PLANNED, data)
    equal(check("real-prints-schema", copy), (0, ""))
    refused_with(
        check("real-prints-files", copy), PLANNED, RECOLOURED[PLANNED][0], source, "no frame"
    )


def test_a_recoloured_frames_source_missing_from_the_case_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A source listed among the frames, but not carried, is refused as one the case lacks."""
    copy = tree()
    (copy.root / ROOT / OFF_PLAN / RECOLOURED[OFF_PLAN][1]).unlink()
    refused_with(check("real-prints-files", copy), OFF_PLAN, RECOLOURED[OFF_PLAN][0], "no frame")


@pytest.mark.parametrize(
    ("edit", "why"),
    [
        (
            (f"--- {ROOT}/bubbler-guard-and-pad-pla-healthy/", f"--- {ROOT}/nowhere/"),
            "which is not a file",
        ),
        ((f"+++ {ROOT}/{PLANNED}/", f"+++ {ROOT}/fan-cut-bridge/"), "no G-code of this case"),
        (("@@ -113147,6 +113147,9 @@", "@@ -113147,7 +113147,9 @@"), "is not 7 lines long"),
        (("@@ -113147,6 +113147,9 @@", "@ -113147,6 +113147,9 @@"), "no hunk header"),
        (("--- tests/", "-- tests/"), "starts with no `---` and `+++`"),
        (("; filament_cooling_moves = 2\n", "; filament_cooling_moves = 2"), "no newline"),
    ],
)
def test_a_diff_that_describes_no_printed_gcode_is_refused(
    check: Run, tree: Callable[[], Tree], edit: tuple[str, str], why: str
) -> None:
    """The diff names a slice the tree carries, makes this case's G-code, and is whole hunks."""
    copy = tree()
    copy.edit(f"{ROOT}/{PLANNED}/fault.diff", *edit)
    refused_with(check("real-prints-files", copy), PLANNED, "fault.diff", why)
    # With no printed file described, no position is held to one.
    equal(check("real-prints-replay", copy), (0, ""))


def test_a_position_past_the_planted_file_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """A planted file's size is the slice's and the diff's; a position past it is refused."""
    copy = tree()
    size = printed_size(copy.root / ROOT / PLANNED)
    data = case_json(copy, PLANNED)
    data["assertions"]["scenarios"][1]["file_position_bytes"] = size
    write_case(copy, PLANNED, data)
    refused_with(
        check("real-prints-replay", copy),
        PLANNED,
        f"past the end of bubbler_guard_and_pad.gcode at {size} bytes",
    )


@pytest.mark.parametrize(
    ("clean", "why"),
    [
        (pointer_to(b"the slice"), "fetch the cases"),
        (b"a slice the diff was never made from\n", "is not the line"),
    ],
)
def test_a_planted_file_is_made_only_from_the_slice_itself(clean: bytes, why: str) -> None:
    """A pointer, or another slice, makes no printed G-code: every line is held to the diff."""
    planted = planted_gcode(REPO_ROOT / ROOT / PLANNED)
    if planted is None:
        pytest.fail(f"{PLANNED} plants no G-code")
    with pytest.raises(PlantedError, match=why):
        apply_planted(planted, clean)


def test_hunks_out_of_order_make_no_printed_gcode() -> None:
    """A hunk starting inside the one before it describes no file the slice could become."""
    planted = Planted(
        clean=Path("slice.gcode"),
        diff=Path(FAULT_DIFF),
        printed=Path("printed.gcode"),
        size=3,
        hunks=(Hunk(2, (b" b\n",)), Hunk(1, (b" a\n",))),
    )
    with pytest.raises(PlantedError, match="overlaps the one before it"):
        apply_planted(planted, b"a\nb\n")


def test_a_case_carrying_its_printed_gcode_plants_none() -> None:
    """A recorded case's own G-code is what it printed, whatever diff it keeps beside it."""
    equal(planted_gcode(REPO_ROOT / FAN), None)
    equal(printed_gcode(REPO_ROOT / FAN), REPO_ROOT / FAN / "fan-cut-test.gcode")


#: A recorded case carrying its printed G-code compressed, and that file's name.
JAM = "petg-spool-jam-air-print"
JAM_XZ = "plate2-pan-bin-scraper-clips.gcode.xz"
#: A small stand-in for a plate's slice, which a copy compresses in place of the real one.
SLICE = b";LAYER_CHANGE\n;Z:0.2\nG1 X1 Y1 E1\n" * 64


def compressed_copy(tree: Callable[[], Tree], printed: bytes, stored: bytes | None = None) -> Tree:
    """A copy whose compressed case holds `stored`, by default `printed` compressed.

    Either way, its record names `printed`'s size and sha256.
    """
    copy = tree()
    path = copy.root / ROOT / JAM / JAM_XZ
    path.write_bytes(lzma.compress(printed, format=lzma.FORMAT_XZ) if stored is None else stored)
    data = case_json(copy, JAM)
    data["compressed_gcode"]["size_bytes"] = len(printed)
    data["compressed_gcode"]["sha256"] = hashlib.sha256(printed).hexdigest()
    write_case(copy, JAM, data)
    return copy


def test_a_compressed_gcode_is_read_as_the_printed_file_it_records(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """Its bytes decompressed, under the name the printer held it by, at its recorded size."""
    copy = compressed_copy(tree, SLICE)
    directory = copy.root / ROOT / JAM
    equal(printed_bytes(directory), SLICE)
    equal(printed_size(directory), len(SLICE))
    equal(printed_gcode(directory), directory / "plate2-pan-bin-scraper-clips.gcode")
    equal(check("real-prints-files", copy), (0, ""))


def test_a_committed_compressed_gcode_is_held_to_its_record_from_its_pointer(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A checkout holding only pointers reads the printed size from the record, not the pointer."""
    copy = tree()
    as_pointers(copy)
    directory = copy.root / ROOT / JAM
    size = printed_size(directory)
    truth(
        size is not None and size > stored_size(directory / JAM_XZ),
        describing="the printed size, larger than the compressed object",
    )
    equal(check("real-prints-files", copy), (0, ""))
    with pytest.raises(CompressedError, match="fetch the cases"):
        printed_bytes(directory)
    data = case_json(copy, JAM)
    data["assertions"]["scenarios"][0]["file_position_bytes"] = size
    write_case(copy, JAM, data)
    refused_with(
        check("real-prints-replay", copy),
        JAM,
        f"past the end of plate2-pan-bin-scraper-clips.gcode at {size} bytes",
    )


@pytest.mark.parametrize(
    ("stored", "why"),
    [
        (lzma.compress(SLICE + b"; one more line\n", format=lzma.FORMAT_XZ), "decompresses to"),
        (SLICE, "is no xz stream"),
    ],
    ids=["other-bytes", "no-xz-stream"],
)
def test_a_compressed_gcode_that_is_not_its_recorded_file_is_refused(
    check: Run, tree: Callable[[], Tree], stored: bytes, why: str
) -> None:
    """Other bytes, or no xz stream at all, are refused by name, and never read as the print's."""
    copy = compressed_copy(tree, SLICE, stored)
    refused_with(check("real-prints-files", copy), JAM, JAM_XZ, why)
    with pytest.raises(CompressedError, match=why):
        printed_bytes(copy.root / ROOT / JAM)


def test_a_compressed_gcode_the_record_does_not_name_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A second `.gcode.xz` beside the recorded one, and a record naming none, are each refused."""
    copy = compressed_copy(tree, SLICE)
    (copy.root / ROOT / JAM / "another.gcode.xz").write_bytes(
        lzma.compress(SLICE, format=lzma.FORMAT_XZ)
    )
    data = case_json(copy, JAM)
    data["sources"]["another.gcode.xz"] = "a second compressed slice"
    write_case(copy, JAM, data)
    refused_with(check("real-prints-files", copy), JAM, "another.gcode.xz", "does not record")
    (copy.root / ROOT / JAM / JAM_XZ).unlink()
    refused_with(check("real-prints-files", copy), JAM, JAM_XZ, "which is not a file")


#: The case whose replay pushes the printer's lines, and its two scenarios that do.
FUNNEL = "petg-funnel-stalls-and-hairs"
RECORDED_LINES = "head-parked-bed-lowered-camera-in-place"
SYNTHETIC_LINES = "camera-knocked-with-the-bed-lowered"


def _funnel_scenario(data: dict[str, Any], scenario: str) -> dict[str, Any]:
    return next(entry for entry in data["assertions"]["scenarios"] if entry["id"] == scenario)


def test_a_recorded_printer_line_the_printer_never_sent_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A `recorded` line is a line of the case's printer output; a synthetic one need not be."""
    copy = tree()
    data = case_json(copy, FUNNEL)
    invented = "Recv: X:202.00 Y:-13.00 Z:69.10 E:91.75 Count A:19200 B:21841 Z:27676"
    _funnel_scenario(data, RECORDED_LINES)["printer_lines"]["lines"][1] = invented
    _funnel_scenario(data, SYNTHETIC_LINES)["printer_lines"]["lines"] = [invented]
    write_case(copy, FUNNEL, data)
    result = check("real-prints-scenarios", copy)
    refused_with(result, FUNNEL, RECORDED_LINES, invented, "no line of printer-output.txt")
    equal(len(result[1].splitlines()), 1, describing=f"one finding, the recorded one:\n{result[1]}")
    (copy.root / ROOT / FUNNEL / "printer-output.txt").unlink()
    refused_with(
        check("real-prints-scenarios", copy), FUNNEL, RECORDED_LINES, "keeps no printer-output.txt"
    )


def test_a_printer_line_that_is_no_position_report_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A printer line is a position report or the firmware's stall line, and no other."""
    copy = tree()
    data = case_json(copy, FUNNEL)
    _funnel_scenario(data, RECORDED_LINES)["printer_lines"]["lines"].insert(
        0, "Recv: echo:busy: processing"
    )
    write_case(copy, FUNNEL, data)
    refused_with(check("real-prints-schema", copy), FUNNEL, "printer_lines", "does not match")


def test_a_stall_line_on_a_scheduled_check_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """A stall has the server record the printer's stop, which gives no scheduled check."""
    copy = tree()
    data = case_json(copy, FUNNEL)
    _funnel_scenario(data, RECORDED_LINES)["printer_lines"]["lines"].insert(
        0, "Recv: E-motor stall detected"
    )
    write_case(copy, FUNNEL, data)
    refused_with(
        check("real-prints-schema", copy),
        FUNNEL,
        "trigger",
        "is not one of ['recorded_alert', 'synthetic_alert']",
    )


def test_a_replay_starting_with_printer_lines_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """No turn holds the print before a replay's first event, so its lines could come too late."""
    copy = tree()
    data = case_json(copy, FUNNEL)
    data["assertions"]["replay"] = data["assertions"]["replay"][1:]
    write_case(copy, FUNNEL, data)
    refused_with(check("real-prints-replay", copy), FUNNEL, RECORDED_LINES, "pushes printer lines")


#: The case whose replay stands the chamber's reports, and its first that stands one.
ROUGH = "petg-funnel-rough-wall-corrections"
HOT = "rough-wall-under-a-hot-chamber"


def test_a_recorded_chamber_report_the_printer_never_sent_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A `recorded` chamber report is a line of the printer output; a synthetic one need not be."""
    copy = tree()
    data = case_json(copy, ROUGH)
    invented = (
        "Recv:  T:251.02/250.00 B:84.95/85.00 X:50.45/36.00 A:52.71/0.00 @:137 B@:73 C@:45.00 "
        "HBR@:255"
    )
    _funnel_scenario(data, HOT)["chamber_report"]["line"] = invented
    write_case(copy, ROUGH, data)
    result = check("real-prints-scenarios", copy)
    refused_with(result, ROUGH, HOT, invented, "no line of printer-output.txt")
    equal(len(result[1].splitlines()), 1, describing=f"one finding, the hot one:\n{result[1]}")
    _funnel_scenario(data, HOT)["chamber_report"]["source"] = "synthetic"
    write_case(copy, ROUGH, data)
    equal(check("real-prints-scenarios", copy)[0], 0, describing="a synthetic report")


def test_a_chamber_report_that_names_no_chamber_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A chamber report is the firmware's temperature report, its chamber's `C@:` in it."""
    copy = tree()
    data = case_json(copy, ROUGH)
    _funnel_scenario(data, HOT)["chamber_report"]["line"] = "Recv:  T:251.02/250.00 B:84.95/85.00"
    write_case(copy, ROUGH, data)
    refused_with(check("real-prints-schema", copy), ROUGH, "chamber_report", "does not match")


def test_a_replay_starting_with_a_chamber_report_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """No turn holds the print before a replay's first event, so its report could come late."""
    copy = tree()
    data = case_json(copy, ROUGH)
    data["assertions"]["replay"] = data["assertions"]["replay"][1:]
    write_case(copy, ROUGH, data)
    refused_with(check("real-prints-replay", copy), ROUGH, HOT, "pushes printer lines")


@pytest.mark.parametrize(
    "scenario", ["visible-fans-still-under-a-hot-chamber", "the-operator-holds-the-chamber-fans"]
)
def test_a_replay_starting_with_an_operators_act_is_refused(
    check: Run, tree: Callable[[], Tree], scenario: str
) -> None:
    """No turn holds the print before a replay's first event, so an operator could come late."""
    copy = tree()
    data = case_json(copy, ROUGH)
    data["assertions"]["replay"] = [scenario]
    write_case(copy, ROUGH, data)
    refused_with(check("real-prints-replay", copy), ROUGH, scenario, "has an operator act")


def test_half_a_fan_reading_is_refused(check: Run, tree: Callable[[], Tree]) -> None:
    """A fan's power and speed come together, as `report-fans` takes them."""
    copy = tree()
    data = case_json(copy, ROUGH)
    reading = _funnel_scenario(data, "visible-fans-still-under-a-hot-chamber")["fan_report"]
    del reading["read"]["filtration_rpm"]
    write_case(copy, ROUGH, data)
    refused_with(check("real-prints-schema", copy), ROUGH, "fan_report", "filtration_rpm")


def test_a_wording_pattern_that_does_not_compile_is_refused(
    check: Run, tree: Callable[[], Tree]
) -> None:
    """A pattern an answer could never be matched with names its scenario."""
    copy = tree()
    data = case_json(copy, FUNNEL)
    _funnel_scenario(data, SYNTHETIC_LINES)["says"].append("camera (moved")
    write_case(copy, FUNNEL, data)
    refused_with(
        check("real-prints-scenarios", copy), FUNNEL, SYNTHETIC_LINES, "camera (moved", "compile"
    )
