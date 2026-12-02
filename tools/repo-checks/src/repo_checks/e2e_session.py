"""One pytest session for every journey project one run of the end-to-end tier selects.

The end-to-end journeys are split into Nx projects by what each exercises, so
that the affected tier selects only the ones a change can break. Nx runs a
target's tasks one after another where `nx.json` says `"parallelism": false`,
as it does for `test-e2e`, because the journeys share the repository root's
builds and its host service manager. Run that way, each project would be a
pytest session of its own, and the long xdist groups — the release build's
journeys, the debug build's — would each hold one worker while the rest of its
session's workers sat idle, then the next session would start. One session over
every selected project is what packs the groups beside the rest of the work.

So the projects carrying `TAG` are run together. `gate_tier` names the ones a
run selects in `VARIABLE`, and Nx then runs each one's `test-e2e` task as
usual, one after another. The first of those tasks to start is the session's
leader: it runs the build tasks every member's target depends on, runs one
session over every member's journeys — the parallel pass, then the journeys
marked `alone` — and records what each member's own journeys did. Each task
after it, and each later invocation in the leader's own command, reads that
record and answers for its own project alone: its exit is its own journeys'
outcome, so Nx's report of which project failed is still true.

A task run with nothing named in `VARIABLE`, or naming a session it is not a
member of, runs its own journeys and nothing else, as it does under
`nx run <project>:test-e2e` by hand.
"""

from __future__ import annotations

import json
import os
import re
import secrets
import sys
import tempfile
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path
from typing import TYPE_CHECKING, NewType

from repo_checks.model import Repo
from repo_checks.shell import run
from repo_checks.tree_lock import TreeLock

if TYPE_CHECKING:
    import pytest

#: The tag a journey project carries to be run in one session with the others.
TAG = "e2e:session"
#: The target whose tasks share the session.
TARGET = "test-e2e"
#: The variable `gate_tier` names the session in, as `<token>:<project>,<project>...`.
VARIABLE = "PRINTOBSERVER_E2E_SESSION"
#: The variable the leader names, to the sessions it starts, the file each pass's
#: outcomes are written to.
OUTCOMES_VARIABLE = "PRINTOBSERVER_E2E_OUTCOMES"
#: Where the session's record is kept, under the tree's own `target`.
RECORDS = Path("target") / "e2e-session"

#: The two passes every journey project's command runs: the parallel session,
#: then the journeys that cannot share the host, after it and alone.
PARALLEL_OPTIONS = ("-n", "auto", "--dist", "loadgroup", "--durations=15")
PARALLEL_MARKS = "not alone"
ALONE_MARKS = "alone"

#: The two commands a journey project's `test-e2e` may be: the parallel pass
#: alone, or both passes where it carries a journey marked `alone`.
SINGLE_PASS = "uv run -q pytest {tests} " + " ".join(PARALLEL_OPTIONS)
BOTH_PASSES = SINGLE_PASS + ' -m "not alone" && uv run -q pytest {tests} -m alone'

#: pytest's exits: everything passed, a test failed, and nothing was collected.
#: Any other is a session that stopped before it could say what its tests did.
PASSED, FAILED, NOTHING_COLLECTED = 0, 1, 5
#: The exit a session refused at its boundary answers with.
REFUSED = 4

TOKEN = re.compile(r"^[0-9a-f]{16}$")
PROJECT_NAME = re.compile(r"^[a-z][a-z0-9-]*$")

#: A session's token: sixteen hex digits, the name its record and lock are kept under.
Token = NewType("Token", str)


class SessionError(ValueError):
    """A session named in a shape, or over projects, no run of the tier could have named."""


class Outcome(StrEnum):
    """What one test did, as the session's outcome hooks record it."""

    PASSED = "passed"
    FAILED = "failed"
    SKIPPED = "skipped"


@dataclass(frozen=True, slots=True)
class Session:
    """One run's session: a token naming its record, and the projects it is over."""

    token: Token
    projects: tuple[str, ...]

    def encode(self) -> str:
        """As `VARIABLE` carries it."""
        return f"{self.token}:{','.join(self.projects)}"

    @classmethod
    def decode(cls, value: str) -> Session:
        """The session `value` names.

        Raises:
            SessionError: If it is not a token and at least one project name.
        """
        token, _, named = value.partition(":")
        projects = tuple(named.split(",")) if named else ()
        if not TOKEN.match(token) or not projects:
            msg = f"{VARIABLE}={value!r} is not `<16 hex digits>:<project>[,<project>...]`"
            raise SessionError(msg)
        malformed = [name for name in projects if not PROJECT_NAME.match(name)]
        if malformed:
            msg = f"{VARIABLE} names {', '.join(map(repr, malformed))}, which are no project names"
            raise SessionError(msg)
        return cls(Token(token), projects)

    @classmethod
    def named(cls, environ: Mapping[str, str]) -> Session | None:
        """The session `environ` names, or none.

        Raises:
            SessionError: As `decode` does.
        """
        value = environ.get(VARIABLE, "")
        return cls.decode(value) if value else None


@dataclass(frozen=True, slots=True)
class Build:
    """One task a member's journeys wait on: a project, and the target of it to run."""

    project: str
    target: str


@dataclass(frozen=True, slots=True)
class Member:
    """One project of a session: its name, its journeys' directory and the builds it waits on."""

    name: str
    tests: str
    builds: tuple[Build, ...]


@dataclass(frozen=True, slots=True)
class ProjectOutcome:
    """What one member's journeys did in a session.

    `stopped` is why its journeys could not all be answered for, empty where
    they could; a member passed when none failed and nothing stopped it.
    """

    tests: int
    failed: tuple[str, ...]
    stopped: str

    @property
    def passed(self) -> bool:
        """Whether every journey of the member's was answered for, and none failed."""
        return not self.failed and not self.stopped

    def to_json(self) -> dict[str, object]:
        """As the session's record keeps it."""
        return {
            "tests": self.tests,
            "failed": list(self.failed),
            "stopped": self.stopped,
            "passed": self.passed,
        }

    @classmethod
    def from_json(cls, value: object, where: str) -> ProjectOutcome:
        """The outcome `value` records, refused unless it is one `to_json` writes.

        Raises:
            SessionError: If `value` is not that shape.
        """
        if not isinstance(value, dict):
            msg = f"{where} is not an object"
            raise SessionError(msg)
        tests, failed, stopped = value.get("tests"), value.get("failed"), value.get("stopped")
        if (
            type(tests) is not int
            or tests < 0
            or not isinstance(failed, list)
            or not all(isinstance(nodeid, str) for nodeid in failed)
            or not isinstance(stopped, str)
        ):
            msg = f"{where} is not `tests` (a count), `failed` (node ids) and `stopped` (a reason)"
            raise SessionError(msg)
        outcome = cls(tests, tuple(failed), stopped)
        if value.get("passed") is not outcome.passed:
            msg = f"{where} says `passed` is {value.get('passed')!r}, which its failures contradict"
            raise SessionError(msg)
        return outcome


@dataclass(frozen=True, slots=True)
class SessionRecord:
    """What a session's leader leaves for every member: who led, each pass's exit, each outcome."""

    leader: str
    exits: tuple[int, ...]
    projects: dict[str, ProjectOutcome]

    def to_json(self) -> dict[str, object]:
        """As the record's file keeps it."""
        return {
            "leader": self.leader,
            "exits": list(self.exits),
            "projects": {name: outcome.to_json() for name, outcome in self.projects.items()},
        }

    @classmethod
    def read(cls, path: Path, session: Session) -> SessionRecord:
        """The record at `path`, refused unless it answers for every one of `session`'s projects.

        Raises:
            SessionError: If the file is not JSON in the shape `to_json` writes,
                or does not answer for exactly the session's projects.
        """
        try:
            value = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, json.JSONDecodeError) as unreadable:
            msg = f"the session's record {path} cannot be read: {unreadable}"
            raise SessionError(msg) from None
        if not isinstance(value, dict):
            msg = f"the session's record {path} is not an object"
            raise SessionError(msg)
        leader, exits, projects = value.get("leader"), value.get("exits"), value.get("projects")
        if (
            not isinstance(leader, str)
            or leader not in session.projects
            or not isinstance(exits, list)
            or not all(type(code) is int for code in exits)
            or not isinstance(projects, dict)
            or set(projects) != set(session.projects)
        ):
            msg = (
                f"the session's record {path} does not name a leader among, exits of, and an "
                f"outcome for each of {', '.join(session.projects)}"
            )
            raise SessionError(msg)
        return cls(
            leader,
            tuple(exits),
            {
                name: ProjectOutcome.from_json(outcome, f"{path}'s outcome for `{name}`")
                for name, outcome in projects.items()
            },
        )


def outcomes_reported(path: Path) -> dict[str, Outcome]:
    """What a pass's reporting process wrote to `path`: each test's node id and its outcome.

    Raises:
        SessionError: If the file is not JSON mapping node ids to `Outcome`s.
    """
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as unreadable:
        msg = f"the pass's outcomes {path} cannot be read: {unreadable}"
        raise SessionError(msg) from None
    known = {outcome.value for outcome in Outcome}
    if not isinstance(value, dict) or not all(
        isinstance(nodeid, str) and isinstance(outcome, str) and outcome in known
        for nodeid, outcome in value.items()
    ):
        msg = f"the pass's outcomes {path} are not node ids, each {', '.join(sorted(known))}"
        raise SessionError(msg)
    return {nodeid: Outcome(outcome) for nodeid, outcome in value.items()}


def members(repo: Repo) -> dict[str, Member]:
    """Every project carrying `TAG` and a `test-e2e` target, by name."""
    from repo_checks import checks_graph

    found: dict[str, Member] = {}
    for project in checks_graph.projects(repo):
        declared = project.targets.get(TARGET)
        if TAG not in project.tags or not isinstance(declared, dict):
            continue
        builds = tuple(
            Build(other, str(entry.get("target", "")))
            for entry in declared.get("dependsOn", [])
            if isinstance(entry, dict)
            for other in entry.get("projects", [])
        )
        found[project.name] = Member(project.name, f"{project.root}/tests", builds)
    return found


def begun(repo: Repo, selected: Iterable[str]) -> Session | None:
    """The session over the journey projects among `selected`, or none where fewer than two are.

    One project alone is its own session already, so nothing is named for it.
    """
    chosen = tuple(sorted(set(selected) & set(members(repo))))
    if len(chosen) < 2:
        return None
    return Session(Token(secrets.token_hex(8)), chosen)


def own_project(repo: Repo, arguments: Sequence[str], invoked_from: Path) -> str | None:
    """The journey project whose journeys directory `arguments` name, or none."""
    by_directory = {
        (repo.root / member.tests).resolve(): name for name, member in members(repo).items()
    }
    for argument in arguments:
        path = (invoked_from / argument.split("::", 1)[0]).resolve()
        if path in by_directory:
            return by_directory[path]
    return None


def record_path(repo: Repo, session: Session) -> Path:
    """Where `session`'s record is kept."""
    return repo.root / RECORDS / f"{session.token}.json"


def answer(repo: Repo, session: Session, own: str) -> int:
    """`own`'s exit in `session`: led here if nothing has led it yet, read off its record after.

    The record is made and read under one lock, so a task Nx started beside the
    leader waits for the record rather than leading a second session.

    Raises:
        SessionError: If `own` is not one of the session's projects.
    """
    if own not in session.projects:
        msg = f"`{own}` is not one of the session's projects: {', '.join(session.projects)}"
        raise SessionError(msg)
    held = TreeLock(repo.root, f"e2e-session-{session.token}.lock")
    held.lock(exclusive=True)
    try:
        path = record_path(repo, session)
        if path.is_file():
            record = SessionRecord.read(path, session)
        else:
            record = lead(repo, session, own)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps(record.to_json(), indent=2), encoding="utf-8")
    finally:
        held.release()
    outcome = record.projects[own]
    # A member that passed says so on stdout; one that failed says what failed
    # where diagnostics go, so a caller reading stdout alone sees no failure as
    # a result.
    print(said(own, record), file=sys.stdout if outcome.passed else sys.stderr, flush=True)
    return PASSED if outcome.passed else FAILED


def said(own: str, record: SessionRecord) -> str:
    """The line `own`'s task ends with: who ran its journeys, and what they did."""
    outcome = record.projects[own]
    where = (
        "led this session"
        if record.leader == own
        else f"ran in the session `{record.leader}:{TARGET}` led"
    )
    verdict = "passed" if outcome.passed else "FAILED"
    lines = [f"e2e-session: {own}: {verdict}: {outcome.tests} tests, {where}"]
    lines.extend(f"e2e-session: {own}: failed: {nodeid}" for nodeid in outcome.failed)
    if outcome.stopped:
        lines.append(f"e2e-session: {own}: {outcome.stopped}")
    return "\n".join(lines)


def lead(repo: Repo, session: Session, own: str) -> SessionRecord:
    """Run the builds and both passes over every member, and answer each member's outcome.

    Raises:
        SessionError: If the session names a project that carries no journeys of
            the tier, or one whose journeys directory is not there.
    """
    known = members(repo)
    unknown = [name for name in session.projects if name not in known]
    if unknown:
        msg = (
            f"the session names {', '.join(map(repr, unknown))}, which carry no `{TARGET}` "
            f"target tagged `{TAG}`"
        )
        raise SessionError(msg)
    chosen = [known[name] for name in session.projects]
    absent = [member.tests for member in chosen if not (repo.root / member.tests).is_dir()]
    if absent:
        msg = f"the session's journeys directories {', '.join(absent)} are not there"
        raise SessionError(msg)
    print(f"e2e-session: {own} leads one session over {', '.join(session.projects)}", flush=True)

    stopped = _build(repo, chosen)
    reported: dict[str, Outcome] = {}
    exits: list[int] = []
    if not stopped:
        journeys = collection_order(repo, chosen)
        try:
            for options in ([*PARALLEL_OPTIONS, "-m", PARALLEL_MARKS], ["-m", ALONE_MARKS]):
                code, outcomes = _pass(repo, [*journeys, *options])
                exits.append(code)
                reported.update(outcomes)
        except SessionError as unreadable:
            stopped = f"the session cannot say what every journey did: {unreadable}"
        else:
            stopped = _unanswered(exits, reported)

    projects: dict[str, ProjectOutcome] = {}
    for member in chosen:
        prefix = f"{member.tests}/"
        mine = {
            nodeid: outcome for nodeid, outcome in reported.items() if nodeid.startswith(prefix)
        }
        failed = tuple(
            sorted(nodeid for nodeid, outcome in mine.items() if outcome is Outcome.FAILED)
        )
        unreached = "" if mine or stopped else f"no journey under {member.tests} was collected"
        projects[member.name] = ProjectOutcome(len(mine), failed, stopped or unreached)
    return SessionRecord(own, tuple(exits), projects)


#: The file names pytest collects journeys from, as its own default `python_files` reads them.
JOURNEY_FILES = ("test_*.py", "*_test.py")


def collection_order(repo: Repo, chosen: Sequence[Member]) -> list[str]:
    """The members' journey files in the order one directory of them all would be collected in.

    The journeys were one directory before they were split into projects, and
    pytest collected them by file name. `--dist loadgroup` hands work out in
    collection order, so that order decides which journey of a long xdist group
    runs first: collected directory by directory instead, the debug build's
    group starts on the Windows-target lint, which competes for every processor
    with the release build from the session's first second rather than after the
    group's quick installer journeys, and the session runs minutes longer. So
    the files are named one by one, by file name across every member. A tree of
    members carrying no journey file answers their directories, so pytest
    collects nothing rather than the whole tree.
    """
    files = sorted(
        (path.name, path.relative_to(repo.root).as_posix())
        for member in chosen
        for pattern in JOURNEY_FILES
        for path in (repo.root / member.tests).glob(pattern)
        if path.is_file()
    )
    return [relative for _, relative in files] or [member.tests for member in chosen]


def _unanswered(exits: Sequence[int], reported: Mapping[str, Outcome]) -> str:
    """Why the passes' exits leave some journey's outcome unknown, or nothing where none is."""
    abnormal = [code for code in exits if code not in {PASSED, FAILED, NOTHING_COLLECTED}]
    if abnormal:
        return (
            f"the session stopped before it could say what every journey did: pytest "
            f"exited {abnormal[0]}"
        )
    if FAILED in exits and Outcome.FAILED not in reported.values():
        return "pytest reported a failure no journey's report carried"
    return ""


def _build(repo: Repo, chosen: Sequence[Member]) -> str:
    """Run every build the members' targets wait on, and answer why that failed, if it did."""
    by_target: dict[str, set[str]] = {}
    for member in chosen:
        for build in member.builds:
            by_target.setdefault(build.target, set()).add(build.project)
    for target, projects in sorted(by_target.items()):
        built = run(
            [
                "bunx",
                "nx",
                "run-many",
                "-t",
                target,
                f"--projects={','.join(sorted(projects))}",
                "--output-style=stream",
            ],
            cwd=repo.root,
            capture=False,
        )
        if built.returncode != 0:
            return (
                f"`{target}` of {', '.join(sorted(projects))}, which the session's journeys "
                f"wait on, failed with exit {built.returncode}, so none of them ran"
            )
    return ""


def _pass(repo: Repo, arguments: Sequence[str]) -> tuple[int, dict[str, Outcome]]:
    """Run one pass of the session, and answer its exit and what each test it reported did.

    Raises:
        SessionError: If the pass wrote outcomes in no shape the hooks below write.
    """
    with tempfile.TemporaryDirectory(prefix="e2e-session-") as scratch:
        outcomes = Path(scratch) / "outcomes.json"
        environment = {k: v for k, v in os.environ.items() if k != VARIABLE}
        environment[OUTCOMES_VARIABLE] = str(outcomes)
        ran = run(
            [sys.executable, "-m", "pytest", *arguments],
            cwd=repo.root,
            env=environment,
            capture=False,
        )
        reported = outcomes_reported(outcomes) if outcomes.is_file() else {}
    return ran.returncode, reported


#: What each test a pass reported did, by node id, kept by the process that
#: reports the session: the xdist controller, or the one process of a pass
#: without workers.
_REPORTED: dict[str, Outcome] = {}


def pytest_runtest_logreport(report: pytest.TestReport) -> None:
    """Keep what one phase of a test said: a failure anywhere wins over a pass or a skip."""
    if report.failed:
        _REPORTED[report.nodeid] = Outcome.FAILED
    elif report.skipped:
        _REPORTED.setdefault(report.nodeid, Outcome.SKIPPED)
    elif report.when == "call":
        _REPORTED.setdefault(report.nodeid, Outcome.PASSED)


def pytest_collectreport(report: pytest.CollectReport) -> None:
    """A module that could not be collected failed, under its own path."""
    if report.failed:
        _REPORTED[report.nodeid] = Outcome.FAILED


def pytest_sessionfinish(session: pytest.Session) -> None:
    """Write what was reported where the leader asked, from the reporting process alone."""
    destination = os.environ.get(OUTCOMES_VARIABLE, "")
    if destination and not hasattr(session.config, "workerinput"):
        Path(destination).write_text(json.dumps(_REPORTED, sort_keys=True), encoding="utf-8")
