"""A person's resume before a check, and how the words of a check's answer are judged.

The resume runs the real `printobserver server` over a real case with its turns
scripted, as `test_replay_wiring` does; the frames are that module's stamped fixture,
and no case's LFS bytes are read.
"""

from __future__ import annotations

from dataclasses import replace
from pathlib import Path

from cases import Moment, read_case
from mock_turn import ScriptedRun
from replay import Assessment
from repo_checks.expect import contains, equal
from test_replay_wiring import CONTEXT
from test_replay_wiring import mock_replay as replayed_with

#: The answer every quiet scripted turn gives.
QUIET: ScriptedRun = {"commands": [CONTEXT], "disposition": "continue"}


def test_a_person_resumes_over_a_reason_before_the_check_it_owes(tmp_path: Path) -> None:
    """A person's pause and resume go through the real program before a periodic check.

    The check is handed the resume, by the operator, over the reason the case names,
    with the job moved on from where it stood.
    """
    case = read_case(
        "petg-funnel-stalls-and-hairs",
        replay=("sound-surface-at-layer-137", "hairs-after-a-persons-resume"),
    )
    done = replayed_with(case, [QUIET], tmp_path)
    equal(
        [point.event_kind for point in done.replayed.points],
        ["periodic_observation", "periodic_observation"],
    )
    prompt = done.turns[1]["prompt"]
    contains(prompt, '"last_resume":{')
    contains(prompt, '"resumed_by":"operator"')
    contains(prompt, case.moments[1].person_resumed_over or "a reason the case names")
    equal(done.replayed.passed, True, describing=done.replayed.failures())


def _unjudged() -> Moment:
    """The funnel's first moment, judging nothing a test does not give it."""
    moment = read_case("petg-funnel-stalls-and-hairs").moments[0]
    return replace(moment, accept_any_of=((),), never=())


def _answer(summary: str, *, escalating: bool = False) -> Assessment:
    return {
        "summary": summary,
        "confidence": "high",
        "should_continue": True,
        "did": "",
        "why": "",
        "escalating": escalating,
        "disposition": "watch",
    }


def test_an_answers_clock_time_and_escalation_are_judged_where_the_case_names_them() -> None:
    """A clock time in the summary and an escalation each fail it; nothing named, nothing."""
    moment = replace(_unjudged(), summary_without_clock_time=True, asks_no_person=True)
    equal(moment.answer_verdict(_answer("Layer 180: hairs over the top; watching.")), None)
    contains(
        moment.answer_verdict(_answer("Hairs over the top at 13:52; watching.")) or "",
        "clock time 13:52",
    )
    contains(
        moment.answer_verdict(_answer("Hairs over the top.", escalating=True)) or "",
        "escalated",
    )
    equal(moment.answer_verdict(None), "it gave no answer to read")
    equal(_unjudged().answer_verdict(_answer("At 13:52.", escalating=True)), None)
