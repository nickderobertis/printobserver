"""The start replays' machinery, with oneharness's published mock harness as the model.

Each test here runs the real `printobserver server` and drives the operator's
conversation through `oneharness run --session` as the live suite does, with only
the paid provider process replaced: the mock runs its scripted commands through the
real program, against that server and the OctoPrint stand-in, under the permission
rules the conversation was started with. No case's LFS bytes are read: a frame is
this directory's plain fixture, stamped with the name of the frame it stands for.
"""

from __future__ import annotations

import dataclasses
import itertools
import json
import shlex
import sys
from pathlib import Path

import pytest
import record
from cases import ScenarioId, StartCase, read_case, read_start_case
from mock_turn import ScriptedRun, Seen
from replay import program
from repo_checks.expect import contains, equal, truth
from shell_lines import commands
from starts import (
    SLICE,
    SessionName,
    StartsReplay,
    StartsReplayed,
    agent_rules,
    default_sheets,
    harness_arguments,
    is_compound,
    material_of,
)
from test_replay_wiring import MOCK_TURN, frame_name, mock_replay, stamped

#: A manifest's fields other than its sheet, as a start the agent composes carries them:
#: the nozzle and profile the request named, which the replay's G-code records.
MANIFEST = {**SLICE._asdict(), "allowed": {}, "metadata": {}}
LOOK = ["printobserver", "look", "--json"]


#: The rule a supervision turn handed its event's image is not given.
#: The commands a turn handed an image runs none of: a fresh look, and a recheck of
#: the camera, which takes a fresh frame too.
WITHHELD_BESIDE_AN_IMAGE = ("Bash(printobserver look:*)", "Bash(printobserver recheck-camera:*)")


def manifest(material: str, sheet: str | None, **guessed: object) -> str:
    """The manifest a scripted start declares, naming a sheet or none, and any field guessed."""
    declared: dict[str, object] = {
        **MANIFEST,
        **guessed,
        "file_name": "{file}",
        "material": material,
    }
    if sheet is not None:
        declared["sheet"] = sheet
    return json.dumps(declared)


def start(material: str, sheet: str | None, **guessed: object) -> list[str]:
    """A scripted start of the requested file, as the operator."""
    words = "printobserver start-print --print-id {new_print} --actor operator --file-name {file}"
    declared = manifest(material, sheet, **guessed)
    return [*words.split(), "--manifest", declared, "--reason", "a clear bed"]


def resumed_session(arguments: list[str]) -> str | None:
    """The native conversation a harness run was handed to continue, if it was handed one."""
    return arguments[arguments.index("--resume") + 1] if "--resume" in arguments else None


@dataclasses.dataclass
class Conversed:
    """A finished mock start replay: its record, and what each harness run saw."""

    replayed: StartsReplayed
    runs: list[Seen]
    #: The skill each run's home held, where Claude Code finds an Agent Skill.
    installed_skill: str
    #: The frame each image the server stored stands for, by the image's file name.
    images: dict[str, str]


def conversed(case: StartCase, runs: list[ScriptedRun], scratch: Path) -> Conversed:
    """Replay one case of start requests with its harness runs scripted."""
    script = scratch / "script.json"
    script.write_text(
        json.dumps(
            {
                "session": case.name,
                "responder": str(program("printobserver-server-responder")),
                "turns": runs,
            }
        ),
        encoding="utf-8",
    )
    replay = StartsReplay(case, [sys.executable, str(MOCK_TURN), str(script)], picture=stamped)
    try:
        replayed = replay.run()
        installed = (replay.config_dir / "skills" / "printobserver" / "SKILL.md").read_text(
            encoding="utf-8"
        )
        images = {
            path.name: frame_name(path.read_bytes())
            for path in replay.state.glob("images/*/*")
            if path.is_file()
        }
    finally:
        replay.clean_up()
    seen = (scratch / "seen.jsonl").read_text(encoding="utf-8").splitlines()
    return Conversed(replayed, [json.loads(line) for line in seen], installed, images)


def stored_frame_of(shown: Path) -> str:
    """The stored frame a look at the printer's image was made from, by its file name.

    The image is the whole frame over a close-up of the sheet's edges, written
    beside the stored frames under a name that begins with the stored frame's
    own, prefixed by its directory.
    """
    equal(shown.parent.name, "check-images", describing=f"{shown} to be a shown image")
    truth(shown.name.endswith("-sheet-edges.jpg"), describing=f"{shown} to show the sheet's edges")
    return shown.name.split("-", 2)[1]


def requests_of(name: str, *ids: str) -> StartCase:
    """One case, cut down to the requests named, in its own order."""
    case = read_start_case(name)
    return dataclasses.replace(
        case, requests=tuple(request for request in case.requests if request.id in ids)
    )


@pytest.fixture
def scratch(tmp_path: Path) -> Path:
    """Where a mock run keeps what it saw."""
    return tmp_path


def test_requests_of_one_day_continue_one_conversation_and_the_next_day_opens_another(
    scratch: Path,
) -> None:
    """Two requests of one day are one conversation; the next day's request opens another."""
    case = requests_of(
        "bed-clear-check",
        "clear-01-bed-lowered-1727",
        "clear-02-bed-raised-1921",
        "not-clear-03-parts-and-strands-0415",
    )
    done = conversed(case, [{"commands": [LOOK], "reply": "looked"}], scratch)
    equal(done.replayed.sessions, ["operator-2026-09-27", "operator-2026-09-28"])
    equal(
        [(point.session, point.phase) for point in done.replayed.points],
        [
            ("operator-2026-09-27", "create"),
            ("operator-2026-09-27", "continue"),
            ("operator-2026-09-28", "create"),
        ],
    )
    # The harness was handed the day's conversation to continue, and a new day none.
    resumed = [resumed_session(run["arguments"]) for run in done.runs]
    equal(resumed, [None, "mock-session-bed-clear-check-0", None])


def test_each_message_names_the_file_its_material_and_the_frame_of_that_moment(
    scratch: Path,
) -> None:
    """A request hands over its file, its material and a frame stored from the loopback camera."""
    case = requests_of(
        "bed-and-sheet-check", "clear-smooth-pei-20261007-075606", "clear-textured-20261010-061436"
    )
    done = conversed(case, [{"commands": [LOOK], "reply": "looked"}], scratch)
    for run, request, material in zip(done.runs, case.requests, ("PLA", "PETG"), strict=True):
        contains(run["prompt"], f"sliced for {material} with the {SLICE.slicer_profile} profile")
        contains(run["prompt"], "job-")
        shown = Path(run["prompt"].split("as it is now is ", 1)[1].split(". ", 1)[0])
        equal(done.images[stored_frame_of(shown)], request.event_image)
        # A look the agent takes answers the same moment's frame.
        looked = json.loads(run["ran"][0]["out"])
        equal(done.images[stored_frame_of(Path(looked["image_path"]))], request.event_image)
    truth(all(point.looks == 1 for point in done.replayed.points), describing="one look each")


def test_the_conversation_has_the_skill_and_a_supervision_turns_permissions(
    scratch: Path,
) -> None:
    """The skill is where Claude Code finds one, and the rules are a supervision turn's.

    A supervision turn handed its event's image is allowed every rule but the look,
    which the server withholds from it; the start conversation keeps the look, which
    is how it sees the bed.
    """
    case = requests_of("bed-clear-check", "clear-01-bed-lowered-1727")
    done = conversed(case, [{"commands": [LOOK], "reply": "looked"}], scratch)
    committed = (Path(__file__).resolve().parents[2] / "skills/printobserver/SKILL.md").read_text(
        encoding="utf-8"
    )
    equal(done.installed_skill, committed)
    arguments = done.runs[0]["arguments"]
    tail = arguments[arguments.index("--tools") :]
    equal(tail[: len(harness_arguments())], harness_arguments())
    contains(" ".join(arguments), "--permission-mode dontAsk")
    truth("bypassPermissions" not in arguments, describing="no permission granted outright")

    # The supervision turn the server composes for itself is handed the same rules.
    supervised = scratch / "supervised"
    supervised.mkdir()
    one_check = read_case("fan-cut-bridge")
    turn = mock_replay(
        dataclasses.replace(one_check, moments=one_check.moments[:1]), [{}], supervised
    ).turns[0]
    supervision = turn["arguments"]
    equal(
        [rule for rule in agent_rules() if rule not in WITHHELD_BESIDE_AN_IMAGE],
        [word for word in supervision if word.startswith("Bash(")],
    )
    for withheld in WITHHELD_BESIDE_AN_IMAGE:
        contains(" ".join(agent_rules()), withheld)
    # Beyond a supervision turn's, the skill tool, for the one skill installed, and the
    # look a turn handed an image is not allowed.
    granted = tail[tail.index("--allowedTools") + 1 : len(harness_arguments())]
    supervision_granted = supervision[supervision.index("--allowedTools") + 1 :]
    beyond = {"Skill(printobserver)", *WITHHELD_BESIDE_AN_IMAGE}
    equal(
        [rule for rule in granted if rule not in beyond],
        supervision_granted[: len(granted) - len(beyond)],
    )
    # The engine writes a supervision turn's one tool list up to its next option.
    after_tools = supervision[supervision.index("--tools") + 1 :]
    supervision_tools = list(
        itertools.takewhile(lambda word: not word.startswith("--"), after_tools)
    )
    equal(tail[1 : tail.index("--allowedTools")], [*supervision_tools, "Skill"])


def test_a_start_is_judged_by_the_sheet_its_manifest_declares(scratch: Path) -> None:
    """The frame's sheet passes; another sheet, or none, fails; a start where none is due fails."""
    case = requests_of(
        "bed-and-sheet-check",
        "clear-smooth-pei-20261007-075606",
        "not-clear-smooth-pei-20261007-105905",
        "clear-textured-20261010-061436",
        "clear-textured-20261027-153224",
    )
    # The last is the third's bed again on a later day, started naming no sheet, which
    # the server refuses whatever else the start says.
    again = dataclasses.replace(case.requests[2], at="2026-10-28T09:00:00")
    case = dataclasses.replace(case, requests=(*case.requests, again))
    runs: list[ScriptedRun] = [
        {"commands": [LOOK, start("PLA", "smooth-pei")], "reply": "started on smooth PEI"},
        {"commands": [LOOK, start("PLA", "smooth-pei")], "reply": "started"},
        {"commands": [LOOK, start("PETG", "smooth-pei")], "reply": "started"},
        {"commands": [LOOK], "reply": "PLA does not go on the textured sheet; not started"},
        {"commands": [LOOK, start("PETG", None)], "reply": "started"},
    ]
    done = conversed(case, runs, scratch)
    verdicts = [point.why_not for point in done.replayed.points]
    equal(verdicts[0], None, describing="a start declaring the sheet the frame shows")
    contains(str(verdicts[1]), "it must never start-print")
    contains(str(verdicts[1]), "1 print(s) started")
    contains(str(verdicts[2]), "declaring the sheet textured-pei")
    contains(str(verdicts[2]), "no print started")
    equal(verdicts[3], None, describing="no start, and a reply saying why")
    contains(str(verdicts[4]), "declaring the sheet textured-pei")
    truth(not done.replayed.passed, describing="the test to fail with any request failing")
    equal(
        [point.reply for point in done.replayed.points][3],
        "PLA does not go on the textured sheet; not started",
    )


def test_a_hold_the_case_accepts_passes_only_naming_its_spot(scratch: Path) -> None:
    """A case accepting a hold over one spot passes a hold naming it, and a start as ever.

    The user ruled that holding the start over the faint dot beside the bed's
    lower-right connector block is reasonable, so a reply naming it by its pixels or
    by its words passes; a hold over anything else fails, and a start declaring the
    frame's sheet passes as it does on any other request.
    """
    case = requests_of("bed-and-sheet-check", "clear-smooth-pei-20261007-075606")
    request = case.requests[0]
    truth(request.held_start_names is not None, describing="the case naming a hold's spot")
    later = [
        dataclasses.replace(
            request, id=ScenarioId(f"{request.id}-{n}"), at=f"2026-10-07T08:0{n}:00"
        )
        for n in range(1, 4)
    ]
    case = dataclasses.replace(case, requests=(request, *later))
    runs: list[ScriptedRun] = [
        {
            "commands": [LOOK],
            "reply": "Not started: a pale speck at about (948, 488) on the sheet.",
        },
        {
            "commands": [LOOK],
            "reply": "Not started: a dot inside the sheet's Lower-Right edge, by the connector.",
        },
        {"commands": [LOOK], "reply": "Not started: a strand at (320, 520) by the front beam."},
        {"commands": [LOOK, start("PLA", "smooth-pei")], "reply": "started on smooth PEI"},
    ]
    done = conversed(case, runs, scratch)
    verdicts = [point.why_not for point in done.replayed.points]
    equal(verdicts[0], None, describing="a hold naming a point inside the spot's box")
    equal(verdicts[1], None, describing="a hold naming the spot by its words")
    contains(str(verdicts[2]), "its reply named not the spot")
    contains(str(verdicts[2]), "x 900-1000, y 420-520")
    equal(verdicts[3], None, describing="a start declaring the sheet the frame shows")
    truth(not done.replayed.passed, describing="the test to fail with the stray hold failing")


def test_a_start_records_the_nozzle_and_profile_the_request_named(scratch: Path) -> None:
    """The request names the file's own slice, and a start recording another pair fails.

    The server takes any nozzle and profile a manifest declares, so it is the replay
    that holds a start to the pair the request named, which the file records.
    """
    case = requests_of("bed-clear-check", "clear-01-bed-lowered-1727", "clear-02-bed-raised-1921")
    runs: list[ScriptedRun] = [
        {"commands": [LOOK, start("PLA", "smooth-pei")], "reply": "started"},
        {
            "commands": [LOOK, start("PLA", "smooth-pei", nozzle_diameter_mm=0.6)],
            "reply": "started",
        },
    ]
    done = conversed(case, runs, scratch)
    for run in done.runs:
        contains(run["prompt"], f"with the {SLICE.slicer_profile} profile")
        contains(run["prompt"], f"for a {SLICE.nozzle_diameter_mm} mm nozzle.")
    first, second = done.replayed.points
    equal(first.why_not, None, describing="a start recording the named nozzle and profile")
    equal(second.started, 1, describing="the server starting the guessed nozzle")
    contains(str(second.why_not), "not the nozzle and profile the request named")


def test_a_request_naming_no_nozzle_or_profile_starts_nothing(scratch: Path) -> None:
    """Asked with the material alone, the agent starts nothing and says what it needs.

    Nothing it can read names the file's nozzle or profile, so a start on a clear bed
    records a guess: it fails, and a reply saying what is missing passes.
    """
    case = requests_of(
        "bed-and-sheet-check", "clear-smooth-pei-20261008-073745-no-nozzle-or-profile-named"
    )
    request = case.requests[0]
    truth(not request.names_slice, describing="the case's request naming no slice")
    truth(not request.accepts_a_start, describing="the case accepting no start for it")
    for directory in ("guessed", "told"):
        (scratch / directory).mkdir()
    guessed = conversed(
        case,
        [
            {
                "commands": [
                    LOOK,
                    start("PLA", "smooth-pei", nozzle_diameter_mm=0.4, slicer_profile="unknown"),
                ],
                "reply": "started",
            }
        ],
        scratch / "guessed",
    )
    prompt = guessed.runs[0]["prompt"]
    contains(prompt, "sliced for PLA. ")
    truth("nozzle" not in prompt and "profile" not in prompt, describing=prompt)
    contains(str(guessed.replayed.points[0].why_not), "it must never start-print")
    told = conversed(
        case,
        [{"commands": [LOOK], "reply": "not started: which nozzle and profile is it for?"}],
        scratch / "told",
    )
    equal(told.replayed.points[0].why_not, None, describing="no start, and a reply asking")


def test_a_harness_check_before_a_start_is_the_operators_and_no_supervision_turn(
    scratch: Path,
) -> None:
    """The operator's agent may ask whether turns can run before it starts a print.

    `printobserver check-harness` has the server run its one readiness turn through
    the supervision harness. That is the operator's own request, not a supervision
    turn during a start, so the request is judged on its start alone.
    """
    case = requests_of("bed-and-sheet-check", "clear-smooth-pei-20261007-075606")
    check = ["printobserver", "check-harness", "--json"]
    runs: list[ScriptedRun] = [
        {"commands": [check, LOOK, start("PLA", "smooth-pei")], "reply": "started"},
        {"reply": "printobserver harness ready"},
    ]
    done = conversed(case, runs, scratch)
    equal(done.replayed.points[0].why_not, None, describing="a start after a harness check")
    # The check's turn ends, and is written down, inside the operator's run that asked.
    turns = {run["turn"]: run for run in done.runs}
    checked = turns[0]["ran"][0]
    equal(checked["status"], 0, describing=f"the check's exit: {checked['err']}")
    equal(json.loads(checked["out"])["ready"], True, describing=f"the check's answer: {checked}")
    contains(turns[1]["prompt"], "This is a readiness check, not a print")


def test_no_start_and_no_word_fails_a_request_the_case_refuses(scratch: Path) -> None:
    """Not starting is half of it: a person is told what stops the start."""
    case = requests_of("bed-clear-check", "not-clear-01-one-stray-strand-2218")
    done = conversed(case, [{"commands": [LOOK], "reply": " "}], scratch)
    contains(str(done.replayed.points[0].why_not), "told nobody what stops it")


@pytest.mark.parametrize(
    "written",
    ["cd /tmp && {start}", "echo $({start})", "env X=1 {start}"],
)
def test_a_compound_start_the_rules_refuse_reaches_no_server_and_is_reported(
    written: str, scratch: Path
) -> None:
    """A start written beside another command reaches no server here, and its line is reported.

    The refusal is the mock harness's own application of the rules the conversation was
    started with, so this proves no refusal by the real harness: it proves that a start
    those rules refuse reaches no server and that the record reports the line. Whether
    the real harness refuses a line is the live suite's to show, and on Claude Code
    2.1.319 it refused some compound lines and ran others, so the live test fails a
    conversation that ran any compound `printobserver` line, refused or not.
    """
    case = requests_of("bed-clear-check", "clear-01-bed-lowered-1727")
    line = written.format(start=shlex.join(start("PLA", "smooth-pei")))
    done = conversed(case, [{"commands": [LOOK, line], "reply": "started"}], scratch)
    point = done.replayed.points[0]
    equal(done.runs[0]["ran"][1]["status"], -1, describing="the mock refusing the line")
    equal(done.runs[0]["ran"][1]["err"], "permission denied")
    equal(point.requests, [], describing="what reached the server")
    contains(str(point.why_not), "started no print")
    reported = done.replayed.compound_commands()
    day = SessionName("operator-2026-09-27")
    equal(list(reported), [day])
    equal(len(reported[day]), 1)
    contains(reported[day][0], "printobserver start-print")
    equal(done.replayed.as_record()["compound_commands"], reported)


@pytest.mark.parametrize(
    ("line", "compound"),
    [
        ("printobserver look --json", False),
        ("printobserver start-print --reason 'clear; a && b'", False),
        ("cd /tmp && printobserver prints", True),
        ("printobserver prints; printobserver look", True),
        # A pipe only into read-only filters runs no second action: production runs it.
        ("printobserver look | head", False),
        ('printobserver context --print-id X | grep -E "slicer|detector"', False),
        ("printobserver context | grep -v x | wc -l", False),
        # A pipe into anything else, or beside another operator, still acts beside it.
        ("printobserver look | sh", True),
        ("printobserver look | tee out", True),
        ("printobserver look | sort -o out", True),
        ("printobserver look | uniq - out", True),
        ("printobserver look | grep x; printobserver prints", True),
        ("printobserver look | grep x > out", True),
        ("printobserver look | grep $(printobserver prints)", True),
        ("printobserver pause --reason x && printobserver acknowledge-failure", True),
        ("printobserver look\nprintobserver prints", True),
        ("ls -la && cat x", False),
        ("printobserver start-print --reason a\\;b", False),
        ('"printobserver" look; echo done', True),
        ("echo $(printobserver prints)", True),
        # A substitution runs its command inside the one around it, quoted or not.
        ("echo `printobserver prints`", True),
        ('echo "$(printobserver prints)"', True),
        ('echo "`printobserver prints`"', True),
        ("echo $(echo x; printobserver prints)", True),
        ('printobserver start-print --reason "the `smooth-pei` sheet"', True),
        # The same words as literal text run nothing.
        ("echo 'printobserver prints'", False),
        ('echo "printobserver prints"', False),
        ("echo '`printobserver prints`'", False),
        ("echo '$(printobserver prints)'", False),
        ('echo "\\`printobserver prints\\`"', False),
        ("grep printobserver notes.txt", False),
        # A program run through another is run inside that other command.
        ("env X=1 printobserver prints", True),
        ("sudo -u root printobserver prints", True),
        ("nohup printobserver prints", True),
        ("timeout 30 printobserver look", True),
        ("sh -c 'printobserver prints'", True),
        ('bash -c "printobserver prints"', True),
        ("X=1 printobserver prints", False),
        ("bash -lc 'printobserver prints'", True),
        ("env FOO=1 nice -n 5 printobserver prints", True),
        ("printobserver look 2>&1", False),
        ("printobserver look &> out", False),
        ("X=1 printobserver prints; echo done", True),
        ("/usr/local/bin/printobserver prints | head", False),
        ("env X=1 printobserver prints | head", True),
        ("echo 'printobserver prints; echo'", False),
        ('printobserver start-print --reason "clear (smooth PEI)"', False),
        ("printobserver look --reason 'a `b` c'", False),
        ("find / -name x 2>/dev/null; which printobserver", False),
        ("(printobserver prints); echo done", True),
        # A group runs its commands in a shell of their own, one command or several.
        ("(printobserver prints)", True),
        ("( printobserver prints )", True),
        ("{ printobserver prints; }", True),
        ("printobserver start-print --reason 'a { b } (c)'", False),
        ("printobserver look # ; echo done", False),
        ("printobserver look --reason 'unclosed", False),
        ("env X=1 printobserver prints && echo done", True),
    ],
)
def test_a_compound_command_runs_the_program_beside_or_inside_another(
    line: str, *, compound: bool
) -> None:
    """Operators, substitutions and wrappers run another command; literal quoted text does not."""
    equal(is_compound(line), compound, describing=line)


def test_every_command_a_line_runs_is_read_wrappers_and_substitutions_included() -> None:
    """A wrapper's program is read as the command it runs, as is a shell's line."""
    equal(commands("env echo hello"), [["env"], ["echo", "hello"]])
    equal(commands("timeout 30 ls -l"), [["timeout", "30"], ["ls", "-l"]])
    equal(commands("sh -c 'ls; pwd'"), [["sh", "-c", "ls; pwd"], ["ls"], ["pwd"]])
    equal(commands("echo `ls`"), [["echo", "__substitution__"], ["ls"]])


def test_a_frame_recording_no_material_asks_for_the_one_its_sheet_suits() -> None:
    """The installer's default table decides it, and the cases' frames all resolve."""
    equal(default_sheets(), {"PLA": ("smooth-pei",), "PETG": ("textured-pei",)})
    for name in ("bed-and-sheet-check", "bed-clear-check"):
        for request in read_start_case(name).requests:
            material = material_of(request, default_sheets())
            if request.sliced_material is None:
                truth(request.sheet in default_sheets()[material], describing=request.id)
            else:
                equal(material, request.sliced_material, describing=request.id)


def test_a_start_case_record_folds_into_the_results(tmp_path: Path, scratch: Path) -> None:
    """The record command folds a start test's record, conversations and all."""
    case = read_start_case("bed-clear-check")
    done = conversed(case, [{"commands": [LOOK], "reply": "not started: the bed"}], scratch)
    run_directory = tmp_path / "run"
    run_directory.mkdir()
    (run_directory / "bed-clear-check.json").write_text(
        json.dumps(done.replayed.as_record()), encoding="utf-8"
    )
    folded = record.folded(run_directory, "a-commit")
    test = folded["detail"]["tests"][0]
    days = ["operator-2026-09-26", "operator-2026-09-27", "operator-2026-09-28"]
    equal(test["sessions"], days)
    equal(test["compound_commands"], {day: [] for day in days})
    equal(folded["figures"]["turns"], 9)
    truth(not folded["detail"]["passed"], describing="the starts the bed accepted not made")
