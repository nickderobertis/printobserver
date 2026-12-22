"""The `printobserver` skill, replaying each real print the way production runs it.

One test per case with a `replay`, discovered from the cases on disk. Each feeds
its events in order through the real server and the shipped harness, as one
continued conversation, and passes only when every decision point does. There is
no rate, no retry and no list of known misses: a failure is fixed at its cause.

`just skilltest -k <case>` runs one. Set `SKILLTEST_RUN_DIR` to keep each test's
record, which is what `just skilltest-record` folds into `results/latest.json`.
"""

from __future__ import annotations

import json
import os
import shutil
import tempfile
from pathlib import Path

import pytest
from cases import is_start_case, read_case, read_start_case, replayed_case_names
from outside import OUTSIDE_ROOT, Outside
from replay import (
    BARE_PROBE_RECORD,
    IMAGE_PROBE_RECORD,
    PROBE_RECORD,
    Replay,
    bare_probe,
    calibration_fallbacks,
    harness_token,
    image_probe,
    installer_compaction,
    kept_harness,
    probe,
    refuse_a_pointer,
)
from repo_checks import expect
from repo_checks.checks_real_prints import printed_bytes
from starts import StartsReplay

RUN_DIR = os.environ.get("SKILLTEST_RUN_DIR", "").strip()
#: The log a replay's server writes under its install, and what a test's copy of it ends in.
SERVER_LOG = "server.log"
SERVER_LOG_SUFFIX = f".{SERVER_LOG}"
#: Where each outside supervisor run's own record is kept under a replay's install, and
#: what a test's copy of them ends in.
OUTSIDE_RECORDS = Path(OUTSIDE_ROOT) / "records"
OUTSIDE_RECORDS_SUFFIX = ".outside-records"


def the_longest_print() -> str:
    """The replayed print with the most supervision checks: the longest conversation.

    Its replay has the port compact that conversation once after its last check when
    no idle compaction completed, so every run measures what one reads and leaves.
    """
    return max(
        (name for name in replayed_case_names() if not is_start_case(name)),
        key=lambda name: sum(1 for moment in read_case(name).moments if not moment.is_outside),
    )


@pytest.mark.parametrize("name", replayed_case_names())
def test_the_agent_supervises_the_print(name: str) -> None:
    """Every decision point meets an accepted outcome and no step it must never take."""
    program = kept_harness()
    if program is None:
        pytest.fail("the shipped harness is not installed: no `claude` is on PATH")
    if harness_token() is None:
        pytest.fail("no credential for the harness: set CLAUDE_CODE_OAUTH_TOKEN, or sign in")
    if is_start_case(name):
        _the_operators_agent_decides_each_start(name, program)
        return
    case = read_case(name)
    replay = Replay(
        case,
        [program],
        gcode=refuse_a_pointer(printed_bytes(case.directory), case.name, case.gcode.name),
        outside=lambda replaying: Outside(replaying, [program]),
        compaction_probe=name == the_longest_print(),
    )
    try:
        replayed = replay.run()
        kept = (name, replayed.as_record(), replayed.transcript, replay.root)
        if RUN_DIR:
            _keep(*kept, Path(RUN_DIR))
        try:
            expect.equal(
                [session["harness_identity"] for session in replayed.ledger["sessions"]],
                ["claude-code"],
                describing=f"{name}'s one conversation",
            )
            # A record with nothing in it is the harness's output, its transcript or
            # the port's record of its calls having moved from where the replay reads
            # them, which it must not pass over. A quiet check runs no command and
            # opens no file, so neither is asked of a print that never needed one.
            for point in replayed.points:
                expect.truth(
                    point.usage and point.models and point.calls,
                    describing=f"{point.moment.id}'s turn to report its usage, models and calls",
                )
            # A watch line asks for a look, so its conversation always ran a command.
            for line in replayed.outside:
                expect.truth(
                    line.report.usage and line.report.models and line.report.commands,
                    describing=(
                        f"{line.moment.id}'s conversation to report usage, models, commands; "
                        f"it {line.why_not or 'passed'}, replying {line.reply!r}"
                    ),
                )
            expect.equal(
                {session: [] for session in replayed.compound_commands()},
                replayed.compound_commands(),
                describing="each printobserver command run on its own",
            )
            expect.equal(
                replayed.configured,
                installer_compaction(),
                describing="the replay's compaction settings, as the installer writes them",
            )
            # A check the latest code would show the three-panel image on a calibrated
            # printer is judged on that image, not on a whole frame the replay fell back
            # to for want of a calibration fitting the case's frames.
            expect.equal(
                calibration_fallbacks(
                    {point.moment.id: point.shown_note for point in replayed.points}
                ),
                {},
                describing=(
                    f"{name}'s checks shown no whole frame for want of a fitting calibration"
                ),
            )
            for turn in replayed.ledger["turns"]:
                for compaction in replayed.ledger["compactions"]:
                    expect.truth(
                        turn["ran_at"] <= compaction["started_at"]
                        or compaction["ended_at"] <= turn.get("started_at", turn["ran_at"]),
                        describing=f"no turn to run beside the compaction {compaction}",
                    )
            expect.truth(
                replayed.passed, describing=f"every decision point:\n{replayed.failures()}"
            )
        except AssertionError as failed:
            # A failure is read from its record, so one is kept wherever the run
            # was asked to keep none.
            if not RUN_DIR:
                directory = Path(tempfile.mkdtemp(prefix=f"skilltest-{name}-"))
                _keep(*kept, directory)
                failed.add_note(f"{name}'s record, transcripts and logs are kept in {directory}")
            raise
    finally:
        replay.clean_up()


def test_the_supervisor_configuration_alone() -> None:
    """One probe turn through the shipped configuration reports what each of its calls read."""
    program = kept_harness()
    if program is None:
        pytest.fail("the shipped harness is not installed: no `claude` is on PATH")
    if harness_token() is None:
        pytest.fail("no credential for the harness: set CLAUDE_CODE_OAUTH_TOKEN, or sign in")
    record = probe(program)
    expect.truth(record["calls"], describing="the probe to report its calls")
    if RUN_DIR:
        directory = Path(RUN_DIR)
        directory.mkdir(parents=True, exist_ok=True)
        (directory / PROBE_RECORD).write_text(json.dumps(record, indent=2), encoding="utf-8")


def test_the_harness_alone() -> None:
    """The probe turn with none of the port's system text reports what each call read."""
    program = kept_harness()
    if program is None:
        pytest.fail("the shipped harness is not installed: no `claude` is on PATH")
    if harness_token() is None:
        pytest.fail("no credential for the harness: set CLAUDE_CODE_OAUTH_TOKEN, or sign in")
    record = bare_probe(program)
    expect.truth(record["calls"], describing="the harness-only probe to report its calls")
    if RUN_DIR:
        directory = Path(RUN_DIR)
        directory.mkdir(parents=True, exist_ok=True)
        (directory / BARE_PROBE_RECORD).write_text(json.dumps(record, indent=2), encoding="utf-8")


def test_the_supervisor_configuration_with_one_check_image() -> None:
    """The probe turn with one case's check image attached reports what each call read."""
    program = kept_harness()
    if program is None:
        pytest.fail("the shipped harness is not installed: no `claude` is on PATH")
    if harness_token() is None:
        pytest.fail("no credential for the harness: set CLAUDE_CODE_OAUTH_TOKEN, or sign in")
    record = image_probe(program)
    expect.truth(record["calls"], describing="the image probe to report its calls")
    expect.equal(
        (record["width"], record["height"]), (1024, 1556), describing="the check image's size"
    )
    if RUN_DIR:
        directory = Path(RUN_DIR)
        directory.mkdir(parents=True, exist_ok=True)
        (directory / IMAGE_PROBE_RECORD).write_text(json.dumps(record, indent=2), encoding="utf-8")


def _keep(
    name: str, record: object, transcript: list[dict[str, object]], root: Path, directory: Path
) -> None:
    """Write a test's record into `directory`, where `just skilltest-record` folds it from.

    Its transcript, the server's log and each outside supervisor run's own record go
    beside it, before the install they were written in is removed: a failed turn or
    line is read from them, and what the record carries of a turn is counts.
    """
    directory.mkdir(parents=True, exist_ok=True)
    (directory / f"{name}.json").write_text(json.dumps(record, indent=2), encoding="utf-8")
    (directory / f"{name}.transcript.jsonl").write_text(
        "".join(json.dumps(line) + "\n" for line in transcript), encoding="utf-8"
    )
    log = root / SERVER_LOG
    if log.is_file():
        shutil.copyfile(log, directory / f"{name}{SERVER_LOG_SUFFIX}")
    records = root / OUTSIDE_RECORDS
    if records.is_dir():
        shutil.copytree(records, directory / f"{name}{OUTSIDE_RECORDS_SUFFIX}", dirs_exist_ok=True)


def _the_operators_agent_decides_each_start(name: str, program: str) -> None:
    """Every start request starts on the sheet the frame shows, or tells a person why not."""
    replay = StartsReplay(read_start_case(name), [program])
    try:
        replayed = replay.run()
        if RUN_DIR:
            _keep(name, replayed.as_record(), replayed.transcript, replay.root, Path(RUN_DIR))
        for point in replayed.points:
            expect.truth(
                point.report.usage and point.report.models,
                describing=f"{point.request.id}'s conversation to report its usage and models",
            )
        # A request whose frame settles it needs no command, but a day of them does.
        expect.truth(
            any(point.report.commands for point in replayed.points),
            describing="the transcript to say what the agent ran",
        )
        expect.equal(
            {session: [] for session in replayed.sessions},
            replayed.compound_commands(),
            describing="each printobserver command run on its own",
        )
        expect.truth(replayed.passed, describing=f"every start request:\n{replayed.failures()}")
    finally:
        replay.clean_up()
