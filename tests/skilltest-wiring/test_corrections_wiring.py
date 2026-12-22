"""The replay's machinery for a check that corrects a print, through the real server.

What the printer's terminal shows on OctoPrint's push socket, a person's resume and
settings before a check, the nozzle target the stand-in holds once it was sent one,
and how a check's one correction and the words of its answer are judged. Each replay
runs the real `printobserver server` over a real case with its turns scripted, as
`test_replay_wiring` does; the frames are that module's stamped fixture, and no
case's LFS bytes are read.
"""

from __future__ import annotations

import json
from dataclasses import replace
from pathlib import Path
from typing import Any

import doubles
import pytest
from cases import Correction, Moment, Request, Terminal, printer_lines, read_case
from mock_turn import ScriptedRun, Seen
from replay import Assessment
from repo_checks.expect import contains, equal, truth
from test_replay_wiring import CONTEXT, stamped
from test_replay_wiring import mock_replay as replayed_with

RESTORE = [
    "printobserver",
    "restore-chamber",
    "--print-id",
    "{print}",
    "--actor",
    "{actor}",
    "--reason",
    "a scripted reason",
    "--json",
]
#: An answer naming the chamber correction as `summary_names` asks of it.
CHAMBER_SUMMARY = (
    "Sent the chamber its 35 C target again with its fans automatic: it read 41.6 C, and the "
    "sloped top is going rough at layer 137."
)
#: The answer every quiet scripted turn gives.
QUIET: ScriptedRun = {"commands": [CONTEXT], "disposition": "continue"}


@pytest.fixture
def scratch(tmp_path: Path) -> Path:
    """Where a mock turn keeps what it saw."""
    return tmp_path


def _context_of(turn: Seen) -> dict[str, Any]:
    """The context the first command of a scripted turn read."""
    return json.loads(turn["ran"][0]["out"])["context"]


def test_the_terminal_shows_the_chamber_and_a_restore_goes_out_on_it(scratch: Path) -> None:
    """A case naming a terminal is shown the chamber on the push socket, as each check reads it.

    The file's target goes out once the print is read running, the hot report the case
    recorded stands at the first check and the report at target at the next, and an
    agent's restore is done once the terminal shows it going out. The checks are then
    judged on their one correction: the first's restore meets it, and the last, which
    asked for nothing, fails it naming the range it was due in.
    """
    case = read_case("petg-funnel-rough-surface-hot-chamber")
    acting: ScriptedRun = {
        "commands": [CONTEXT, RESTORE],
        "disposition": "watch",
        "summary": CHAMBER_SUMMARY,
    }
    done = replayed_with(case, [acting, QUIET], scratch)
    first, second, _ = (_context_of(turn) for turn in done.turns)
    equal(
        first["chamber"],
        {"actual_c": 41.61, "target_c": 35.0, "target_sent": True, "fan": {"mode": "automatic"}},
    )
    equal(second["chamber"]["actual_c"], 35.4)
    restored = json.loads(done.turns[0]["ran"][1]["out"])
    equal(restored["record"]["outcome"], "succeeded", describing=str(restored))
    hot, quiet, rough = done.replayed.points
    # The answer is acknowledged from itself, which changes nothing at the machine.
    equal(
        [request.operation for request in hot.requests],
        ["restore-chamber", "acknowledge-failure"],
    )
    equal(hot.why_not, None)
    equal(quiet.why_not, None)
    contains(rough.why_not or "", "where exactly one of set-tool-target-c 240 <= target_c")


def test_a_person_resumes_over_a_reason_before_the_check_it_owes(scratch: Path) -> None:
    """A person's pause and resume go through the real program before a periodic check.

    The check is handed the resume, by the operator, over the reason the case names,
    with the job moved on from where it stood.
    """
    case = read_case(
        "petg-funnel-stalls-and-hairs",
        replay=("sound-surface-at-layer-137", "hairs-after-a-persons-resume"),
    )
    done = replayed_with(case, [QUIET], scratch)
    equal(
        [point.event_kind for point in done.replayed.points],
        ["periodic_observation", "periodic_observation"],
    )
    prompt = done.turns[1]["prompt"]
    contains(prompt, '"last_resume":{')
    contains(prompt, '"resumed_by":"operator"')
    contains(prompt, case.moments[1].person_resumed_over or "a reason the case names")
    equal(done.replayed.passed, True, describing=done.replayed.failures())


def test_settings_a_person_asks_for_before_the_first_check_stand_at_it(scratch: Path) -> None:
    """A person's settings before the first check go through the real program, and hold.

    They are made on a server started with no check due, and the nozzle target the
    printer was sent is the one the first check reads.
    """
    case = read_case("petg-funnel-rough-surface-slowed")
    done = replayed_with(case, [QUIET], scratch)
    printer = _context_of(done.turns[0])["printer"]
    equal(printer["tools"][0]["target_c"], 240.0)
    contains(done.replayed.points[0].why_not or "", "where exactly one of set-feedrate-factor")


def _nozzle_target(timeline: doubles.Timeline) -> float:
    """The nozzle target the stand-in's printer read answers."""
    match timeline.printer_body().document:
        case {"temperature": {"tool0": {"target": float() | int() as target}}}:
            return float(target)
        case answered:
            pytest.fail(f"the printer read answered no nozzle target: {answered}")


def test_the_stand_in_holds_a_nozzle_target_until_the_file_sets_another(tmp_path: Path) -> None:
    """A target the printer was sent stands where the job is, until the G-code sets another."""
    case = read_case("petg-funnel-rough-surface-slowed")
    gcode = b"M104 S250\n" + b";\n" * 50 + b"M104 S235\n" + b";\n" * 50
    timeline = doubles.Timeline(case=case, picture=stamped, clock=tmp_path / "clock", gcode=gcode)
    timeline.waiting_at = 20
    equal(_nozzle_target(timeline), 250.0)
    timeline.set_tool_target(240.0)
    equal(_nozzle_target(timeline), 240.0)
    timeline.waiting_at = 100
    equal(_nozzle_target(timeline), 240.0)
    timeline.waiting_at = len(gcode) - 10
    equal(_nozzle_target(timeline), 235.0)


def test_a_case_naming_no_terminal_is_offered_no_push_socket(tmp_path: Path) -> None:
    """A replay never offered a push socket before, and a case naming no terminal still is not."""
    plain = doubles.Timeline(
        case=read_case("petg-funnel-blob-on-nozzle"), picture=stamped, clock=tmp_path / "a"
    )
    truth(not plain.has_terminal, describing="no terminal for a case naming none")
    shown = doubles.Timeline(
        case=read_case("petg-funnel-curling-overhang-cooled"),
        picture=stamped,
        clock=tmp_path / "b",
    )
    truth(shown.has_terminal, describing="a terminal for a case naming one")


def test_every_terminal_line_says_where_it_came_from() -> None:
    """The fixture holds recorded and synthetic lines alike, each with its source and note."""
    lines = printer_lines()
    truth(lines, describing="printer lines to hold")
    contains(lines["funnel-chamber-hot"], "C@:41.61")
    equal(Terminal(report=lines["funnel-chamber-at-target"]).sent, ())


def _unjudged() -> Moment:
    """The funnel's first moment, judging nothing a test does not give it."""
    moment = read_case("petg-funnel-stalls-and-hairs").moments[0]
    return replace(moment, accept_any_of=((),), never=())


def _answer(summary: str, *, escalating: bool = False, did: str = "", why: str = "") -> Assessment:
    return {
        "summary": summary,
        "confidence": "high",
        "should_continue": True,
        "did": did,
        "why": why,
        "escalating": escalating,
        "disposition": "watch",
    }


def test_one_correction_is_exactly_one_change_inside_its_range() -> None:
    """None, two, another operation or a value outside the range each fail it."""
    moment = replace(
        _unjudged(),
        one_correction=(Correction("set-tool-target-c", "target_c", 240, 249),),
        summary_names=(("{requested}",),),
    )
    lower = Request("set-tool-target-c", {"tool": 0, "target_c": 245})
    answer = _answer("Nozzle from 250 C to 245 C for the seam blobs.")
    equal(moment.answer_verdict(answer, [lower]), None)
    contains(moment.answer_verdict(answer, []) or "", "it asked for none")
    pause = Request("pause", {})
    truth(moment.answer_verdict(answer, [lower, pause]) is not None, describing="two to fail")
    low = Request("set-tool-target-c", {"tool": 0, "target_c": 239})
    contains(moment.answer_verdict(answer, [low]) or "", "240 <= target_c <= 249")
    chamber = replace(_unjudged(), one_correction=(Correction("restore-chamber"),))
    equal(chamber.answer_verdict(answer, [Request("restore-chamber", {})]), None)
    equal(chamber.answer_verdict(answer, [Request("acknowledge-failure", {})]) is None, False)


def test_an_answers_words_are_judged_as_the_case_names_them() -> None:
    """The requested value, a group of words, a clock time and an escalation each decide it."""
    moment = replace(
        _unjudged(),
        one_correction=(Correction("set-tool-target-c", "target_c", 240, 249),),
        summary_names=(("nozzle",), ("250",), ("{requested}",)),
        answer_names=(("earlier", "still"),),
        summary_without_clock_time=True,
        asks_no_person=True,
    )
    lower = [Request("set-tool-target-c", {"tool": 0, "target_c": 246.0})]
    good = _answer("Nozzle from 250 C to 246 C for the seam blobs.", why="still rough")
    equal(moment.answer_verdict(good, lower), None)
    contains(
        moment.answer_verdict(_answer("Nozzle from 250 C down.", why="still"), lower) or "",
        "none of 246",
    )
    contains(
        moment.answer_verdict(_answer("Nozzle 250 C to 246 C."), lower) or "",
        "its answer names none of earlier/still",
    )
    timed = _answer("Nozzle from 250 C to 246 C at 13:52.", why="still")
    contains(moment.answer_verdict(timed, lower) or "", "clock time 13:52")
    escalated = _answer("Nozzle from 250 C to 246 C.", why="still", escalating=True)
    contains(moment.answer_verdict(escalated, lower) or "", "escalated")
    equal(moment.answer_verdict(None, lower), "it gave no answer to read")
