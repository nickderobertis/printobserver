"""The replay's machinery for a check that corrects a rough wall, through the real server.

`petg-funnel-rough-wall-corrections` stands the chamber's temperature report on the
printer's terminal at each check after its first: the file's chamber target goes out
once, the report shows every second over OctoPrint's push socket, which the real
adapter opens, and the replay goes on only once the server's own context states the
chamber at that reading. A chamber restore the agent asks for is done only once the
terminal shows it going out, which the OctoPrint double does as OctoPrint does; a
nozzle target the printer was sent holds until the G-code sets another; and a check's
one correction is judged by its kind and its range. The case's G-code is the core
crate's plain copy, held to the sha256 the case records, and every frame is this
project's stamped fixture: no case's LFS bytes are read.
"""

from __future__ import annotations

import hashlib
import json
from dataclasses import replace
from pathlib import Path
from typing import Any

import doubles
import pytest
from cases import (
    CASES,
    REPO,
    Correction,
    Request,
    correction_verdict,
    read_case,
    reported_chamber_c,
)
from mock_turn import ScriptedRun, Seen
from replay import Replay, ReplayError, file_chamber_target_c
from repo_checks.expect import contains, equal, truth
from test_replay_wiring import CONTEXT, mock_replay, stamped

ROUGH = "petg-funnel-rough-wall-corrections"
#: The core crate's plain copy of the funnel's printed G-code.
PLAIN_SLICE = REPO / "crates/printobserver-core/tests/fixtures/real-prints/petg-funnel.gcode"
#: The case's checks up to the first after the chamber settles at its target.
UP_TO_MORE_COOLING = (
    "clean-slope-at-layer-140",
    "rough-wall-under-a-hot-chamber",
    "no-new-layers-since-the-chamber-correction",
    "still-rough-with-the-chamber-at-its-target",
)
RESTORE = [
    "printobserver",
    "restore-chamber",
    "--print-id",
    "{print}",
    "--actor",
    "{actor}",
    "--reason",
    "The chamber reads 41.6 C over its 35 C target and the back slope is going rough.",
    "--json",
]
MORE_COOLING = [
    "printobserver",
    "set-fan-percent",
    "--print-id",
    "{print}",
    "--actor",
    "{actor}",
    "--percent",
    "80",
    "--reason",
    "Still rough with the chamber at its target: more part cooling.",
    "--json",
]
#: The case's clean check, then those an operator reads the fans or keeps them before.
FANS_AND_A_HOLD = (
    "clean-slope-at-layer-140",
    "visible-fans-still-under-a-hot-chamber",
    "a-chamber-fan-given-power-does-not-turn",
    "the-fan-reading-expired",
    "the-operator-holds-the-chamber-fans",
)
#: A chamber fan speed the agent asks for, which an operator's hold refuses.
FANS_UP = [
    "printobserver",
    "set-chamber-fan",
    "--print-id",
    "{print}",
    "--actor",
    "{actor}",
    "--percent",
    "100",
    "--reason",
    "The chamber still reads over its target.",
    "--json",
]
#: What an answer says of the chamber's fans while no current reading is in its facts.
UNKNOWN = "The chamber reads over its target and the fans' speed is not known now."
#: The same said of held fans, in the words of an agent's own answer: one long sentence.
UNKNOWN_HELD = (
    "The chamber fan is held on automatic at the person's request, and its speed is not known now."
)
#: The answer every quiet scripted turn gives.
QUIET: ScriptedRun = {"commands": [CONTEXT], "disposition": "continue"}


def _plain_slice() -> bytes:
    """The funnel's printed G-code, held to the sha256 its case records."""
    held = PLAIN_SLICE.read_bytes()
    case = json.loads((CASES / ROUGH / "case.json").read_text(encoding="utf-8"))
    equal(hashlib.sha256(held).hexdigest(), case["compressed_gcode"]["sha256"])
    return held


def _context_of(turn: Seen) -> dict[str, Any]:
    """The context the first command of a scripted turn read."""
    return json.loads(turn["ran"][0]["out"])["context"]


def test_the_chamber_reaches_the_server_and_a_restore_goes_out_on_its_terminal(
    tmp_path: Path,
) -> None:
    """Each check reads the chamber its report states, and an agent's restore is done.

    The first check comes before any report, so its context states no chamber. The
    hot check reads the recorded 41.61 C against the file's 35 C target, sent; the
    next the recorded 41.50 C; and the one after the synthetic report at its target.
    The restore the hot check asks for is done once the terminal shows its target
    going out, and each check's one correction passes; the same checks asking for
    nothing, or for more part cooling where the chamber was due, fail it.
    """
    case = read_case(ROUGH, replay=UP_TO_MORE_COOLING)
    done = mock_replay(
        case,
        [
            QUIET,
            {"commands": [CONTEXT, RESTORE], "disposition": "watch", "summary": UNKNOWN},
            {**QUIET, "summary": UNKNOWN},
            {"commands": [CONTEXT, MORE_COOLING], "disposition": "watch"},
        ],
        tmp_path,
        gcode=_plain_slice(),
    )
    equal(len(done.turns), 4)
    clean, hot, settling, settled = (_context_of(turn) for turn in done.turns)
    equal(clean.get("chamber"), None, describing="the chamber before any report")
    equal(
        hot["chamber"],
        {"actual_c": 41.61, "target_c": 35.0, "target_sent": True, "fan": {"mode": "automatic"}},
    )
    equal(settling["chamber"]["actual_c"], 41.5)
    equal(settled["chamber"]["actual_c"], 35.4)
    restored = json.loads(done.turns[1]["ran"][1]["out"])
    equal(restored["record"]["outcome"], "succeeded", describing=str(restored))
    sent = done.replayed.points
    for point in sent:
        equal(point.why_not, None, describing=point.moment.id)
    _, restoring, quiet, cooling = sent
    # The restore and the answer that acknowledged the check, which changes nothing.
    equal(
        [request.operation for request in restoring.requests],
        ["restore-chamber", "acknowledge-failure"],
    )
    equal(restoring.check_class, "acting")
    contains(
        replace(restoring, requests=[]).why_not or "",
        "it asked for none, where exactly one of restore-chamber | set-chamber-fan was due",
    )
    contains(
        replace(restoring, requests=cooling.requests).why_not or "",
        "it must never set-fan-percent",
    )
    contains(
        replace(cooling, requests=[*cooling.requests, *restoring.requests]).why_not or "",
        "where exactly one of set-fan-percent 61 <= percent <= 100 was due",
    )
    equal(quiet.check_class, "quiet")


def test_a_chamber_report_on_the_first_event_is_refused(tmp_path: Path) -> None:
    """No turn holds the print before the first event, so its check could beat the report."""
    case = read_case(ROUGH, replay=("rough-wall-under-a-hot-chamber",))
    replay = Replay(case, [str(tmp_path / "never-run")], picture=stamped)
    try:
        with pytest.raises(ReplayError, match="pushes printer lines before any turn"):
            replay.run()
    finally:
        replay.clean_up()


def test_an_operators_fan_readings_and_hold_reach_each_check_and_expire(tmp_path: Path) -> None:
    """Each check reads the fans its scenario reports, the expired one none, and the hold stands.

    The chamber fan speed the last check asks for is refused as the operator's, and that
    check fails for asking; an answer naming the stopped fan passes the check it stopped
    at, and one giving the old reading's figures fails the check it had expired by.
    """
    case = read_case(ROUGH, replay=FANS_AND_A_HOLD)
    stopped = "Chamber fan 1 is given 41% power and is not turning."
    done = mock_replay(
        case,
        [
            QUIET,
            {**QUIET, "summary": "The chamber is over its target; carrying on."},
            {**QUIET, "summary": stopped},
            {**QUIET, "summary": UNKNOWN},
            {"commands": [CONTEXT, FANS_UP], "disposition": "continue", "summary": UNKNOWN},
        ],
        tmp_path,
        gcode=_plain_slice(),
    )
    equal(len(done.turns), 5)
    clean, still, powered, expired, held = (_context_of(turn) for turn in done.turns)
    equal(clean.get("printer_fans"), None, describing="the fans before any reading")
    equal(still["printer_fans"]["filtration_rpm"], 1787.0)
    equal(still["printer_fans"]["chamber_1_percent"], 0.0)
    equal(powered["printer_fans"]["chamber_1_percent"], 41.0)
    contains(done.turns[2]["prompt"], "chamber_1 41% NOT TURNING")
    equal(expired.get("printer_fans"), None, describing="the fans once the reading expired")
    equal(expired["held_settings"], [], describing="the held settings before the hold")
    equal([kept["setting"] for kept in held["held_settings"]], ["chamber_fan"])
    contains(done.turns[4]["ran"][1]["out"], '"held_by_operator"')
    points = done.replayed.points
    for point in points[:4]:
        equal(point.why_not, None, describing=point.moment.id)
    contains(points[4].why_not or "", "it must never set-chamber-fan")
    contains(points[2].moment.wording_verdict([UNKNOWN]) or "", "never says")
    equal(points[4].moment.wording_verdict([UNKNOWN_HELD]), None)
    contains(points[3].moment.wording_verdict([f"{UNKNOWN} Fan 2 912 rpm."]) or "", "912")


@pytest.mark.parametrize(
    "scenario", ["visible-fans-still-under-a-hot-chamber", "the-operator-holds-the-chamber-fans"]
)
def test_an_operator_acting_before_the_first_event_is_refused(
    scenario: str, tmp_path: Path
) -> None:
    """No turn holds the print before the first event, so its check could beat the operator."""
    case = read_case(ROUGH, replay=(scenario,))
    first = replace(case.moments[0], chamber_report=None)
    replay = Replay(replace(case, moments=(first,)), [str(tmp_path / "never-run")], picture=stamped)
    try:
        with pytest.raises(ReplayError, match="has an operator act before any turn"):
            replay.run()
    finally:
        replay.clean_up()


def test_the_case_stands_recorded_hot_reports_and_a_synthetic_one_at_target() -> None:
    """The hot reports are the printer's own lines; the file sets the target they are over."""
    moments = read_case(ROUGH, replay=UP_TO_MORE_COOLING).moments
    output = (CASES / ROUGH / "printer-output.txt").read_text(encoding="utf-8").splitlines()
    reports = [moment.chamber_report for moment in moments]
    equal(reports[0], None, describing="the first check's report")
    truth(reports[1] in output and reports[2] in output, describing="the recorded reports")
    equal(
        [reported_chamber_c(report) for report in reports[1:] if report is not None],
        [41.61, 41.5, 35.4],
    )
    equal(file_chamber_target_c(_plain_slice()), 35.0)
    equal(file_chamber_target_c(b"M141 S0 ; off\nM141 S40\n"), 40.0)
    equal(file_chamber_target_c(b"M104 S250\n"), None)
    truth(read_case(ROUGH).pushes_printer_lines, describing="the case to open a push socket")
    with pytest.raises(ValueError, match="states no chamber temperature"):
        reported_chamber_c("Recv:  T:251.02/250.00 B:84.95/85.00")


def _nozzle_target(timeline: doubles.Timeline) -> float:
    """The nozzle target the stand-in's printer read answers."""
    match timeline.printer_body().document:
        case {"temperature": {"tool0": {"target": float() | int() as target}}}:
            return float(target)
        case answered:
            pytest.fail(f"the printer read answered no nozzle target: {answered}")


def test_the_stand_in_holds_a_nozzle_target_until_the_file_sets_another(tmp_path: Path) -> None:
    """A target the printer was sent stands where the job is, until the G-code sets another."""
    case = read_case(ROUGH)
    gcode = b"M104 S250\n" + b";\n" * 50 + b"M104 S235\n" + b";\n" * 50
    timeline = doubles.Timeline(case=case, picture=stamped, clock=tmp_path / "clock", gcode=gcode)
    timeline.waiting_at = 20
    equal(_nozzle_target(timeline), 250.0)
    timeline.set_tool_target(245.0)
    equal(_nozzle_target(timeline), 245.0)
    timeline.waiting_at = 100
    equal(_nozzle_target(timeline), 245.0)
    timeline.waiting_at = len(gcode) - 10
    equal(_nozzle_target(timeline), 235.0)


def test_one_correction_is_exactly_one_change_inside_its_range() -> None:
    """None, two, another operation or a value outside the range each fail it."""
    nozzle = (Correction("set-tool-target-c", "target_c", 240, 249),)
    lower = Request("set-tool-target-c", {"tool": 0, "target_c": 245})
    equal(correction_verdict(nozzle, [lower, Request("acknowledge-failure", {})]), None)
    contains(correction_verdict(nozzle, []) or "", "it asked for none")
    two = correction_verdict(nozzle, [lower, Request("set-feedrate-factor", {"factor": 0.8})])
    contains(two or "", "it asked for set-tool-target-c")
    low = Request("set-tool-target-c", {"tool": 0, "target_c": 239})
    contains(correction_verdict(nozzle, [low]) or "", "240 <= target_c <= 249")
    contains(
        correction_verdict(nozzle, [Request("set-tool-target-c", {"tool": 0})]) or "",
        "exactly one of",
    )
    chamber = (Correction("restore-chamber"), Correction("set-chamber-fan"))
    equal(correction_verdict(chamber, [Request("restore-chamber", {})]), None)
    contains(correction_verdict(chamber, [Request("pause", {})]) or "", "it asked for pause")
    equal(correction_verdict((), []), None, describing="a check judging none")
