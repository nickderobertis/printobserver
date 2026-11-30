"""The end-to-end tier's one session, led by its first task and answered by every member.

Each case builds a tree of journey projects of its own — a `project.json` and a
`tests` directory each, whose `conftest.py` takes the session's outcome hooks
as every journey project's does — and drives `repo_checks.e2e_session` over it
with real pytest sessions: the leader's two passes run for real, under xdist,
and what each member answers is read off the record they leave. The one
program stood in for is Nx, which the leader asks for the builds its members
wait on, as a program on `PATH` recording what it was asked.
"""

from __future__ import annotations

import json
import os
import sys
from collections.abc import Callable
from pathlib import Path
from typing import cast

import pytest
from repo_checks import e2e_session, gate_tier
from repo_checks.e2e_session import Session, SessionError
from repo_checks.expect import contains, equal, truth
from repo_checks.model import Repo
from treecopy import REPO_ROOT

#: What every member's `conftest.py` holds: the outcome hooks, as `journey_session` hands them on.
CONFTEST = """
from repo_checks.e2e_session import pytest_collectreport as pytest_collectreport
from repo_checks.e2e_session import pytest_runtest_logreport as pytest_runtest_logreport
from repo_checks.e2e_session import pytest_sessionfinish as pytest_sessionfinish
"""

PASSING = """
import pytest

def test_it_passes():
    pass

@pytest.mark.alone
def test_it_passes_alone():
    pass
"""

FAILING = """
def test_it_passes_too():
    pass

def test_it_fails():
    assert False, "the defect this member's journey found"
"""

#: A pytest configuration of the tree's own, so its sessions are rooted there.
PYTEST_INI = "[pytest]\nmarkers =\n    alone: run after the parallel pass\n"

#: The stand-in for Nx: it records what it was asked, and exits as `NX_EXIT` says.
NX = """
import json, os, sys
with open(os.environ["NX_RECORD"], "a", encoding="utf-8") as record:
    record.write(json.dumps(sys.argv[1:]) + "\\n")
sys.exit(int(os.environ.get("NX_EXIT", "0")))
"""


def project(
    root: Path,
    name: str,
    *,
    tests: dict[str, str] | None = None,
    builds: tuple[str, ...] = (),
    tagged: bool = True,
) -> None:
    """Write one project of the tree: its `project.json` and, where given, its journeys."""
    directory = root / name
    directory.mkdir(parents=True)
    target: dict[str, object] = {"command": f"uv run -q pytest {name}/tests"}
    if builds:
        target["dependsOn"] = [{"projects": list(builds), "target": "build"}]
    declared = {
        "name": name,
        "tags": [e2e_session.TAG] if tagged else [],
        "targets": {e2e_session.TARGET: target},
    }
    (directory / "project.json").write_text(json.dumps(declared), encoding="utf-8")
    if tests is not None:
        (directory / "tests").mkdir()
        (directory / "tests" / "conftest.py").write_text(CONFTEST, encoding="utf-8")
        for file, source in tests.items():
            (directory / "tests" / file).write_text(source, encoding="utf-8")


@pytest.fixture
def tree(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Callable[[], Repo]:
    """A tree of two journey projects, `alpha` passing and `beta` failing, and Nx stood in.

    `alpha` waits on `gamma`'s build, as a member that runs the program waits on
    `printobserver:build`; `gamma` carries no journeys of the tier.
    """
    root = tmp_path / "tree"
    root.mkdir()
    (root / "pytest.ini").write_text(PYTEST_INI, encoding="utf-8")
    project(root, "alpha", tests={"test_alpha.py": PASSING}, builds=("gamma",))
    project(root, "beta", tests={"test_beta.py": FAILING})
    project(root, "gamma", tagged=False)

    programs = tmp_path / "programs"
    programs.mkdir()
    nx = programs / "bunx"
    nx.write_text(f"#!{sys.executable}\n{NX}", encoding="utf-8")
    nx.chmod(0o755)
    monkeypatch.setenv("PATH", f"{programs}{os.pathsep}{os.environ['PATH']}")
    monkeypatch.setenv("NX_RECORD", str(tmp_path / "nx.jsonl"))
    monkeypatch.setenv("PYTHONPATH", str(REPO_ROOT / "tools" / "repo-checks" / "src"))
    monkeypatch.setenv("PYTEST_XDIST_AUTO_NUM_WORKERS", "2")
    monkeypatch.delenv(e2e_session.VARIABLE, raising=False)
    monkeypatch.delenv("PYTEST_ADDOPTS", raising=False)
    return lambda: Repo(root)


def asked_of_nx(tmp_path: Path) -> list[list[str]]:
    """Every invocation the stand-in Nx recorded."""
    record = tmp_path / "nx.jsonl"
    if not record.is_file():
        return []
    return [json.loads(line) for line in record.read_text(encoding="utf-8").splitlines()]


SESSION = Session("0123456789abcdef", ("alpha", "beta"))


class Configured:
    """A session's configuration as the outcome hook reads it: whether it is a worker's."""

    def __init__(self, *, worker: bool) -> None:
        """A worker's carries `workerinput`, as xdist gives one; the reporter's does not."""
        if worker:
            self.workerinput: dict[str, str] = {}


class Ended:
    """A finished session, as the outcome hook reads it: its configuration."""

    def __init__(self, config: Configured) -> None:
        """The session whose configuration is `config`."""
        self.config = config


def ended(*, worker: bool) -> pytest.Session:
    """A finished session of a worker's, or of the process reporting the session."""
    return cast("pytest.Session", Ended(Configured(worker=worker)))


@pytest.mark.skipif(sys.platform == "win32", reason="the stand-in Nx is a script run by its #!")
def test_the_first_member_leads_and_every_member_answers_for_its_own_journeys(
    tree: Callable[[], Repo], tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    """One session runs both members; the passing one exits 0, the failing one 1, naming it."""
    repo = tree()

    equal(e2e_session.answer(repo, SESSION, "alpha"), 0, describing="the leader, whose all pass")
    led = capsys.readouterr().out
    equal(e2e_session.answer(repo, SESSION, "beta"), 1, describing="the member whose one fails")
    answered = capsys.readouterr().out

    contains(led, "e2e-session: alpha leads one session over alpha, beta")
    contains(led, "e2e-session: alpha: passed: 2 tests, led this session")
    contains(
        answered, "e2e-session: beta: FAILED: 2 tests, ran in the session `alpha:test-e2e` led"
    )
    contains(answered, "e2e-session: beta: failed: beta/tests/test_beta.py::test_it_fails")
    truth("test_it_passes_too" not in answered, describing="only the failure named")
    equal(
        asked_of_nx(tmp_path),
        [["nx", "run-many", "-t", "build", "--projects=gamma", "--output-style=stream"]],
        describing="the builds the leader ran, once, before its passes",
    )
    record = json.loads(e2e_session.record_path(repo, SESSION).read_text(encoding="utf-8"))
    equal(record["exits"], [1, 0], describing="the parallel pass, then the `alone` pass")


@pytest.mark.skipif(sys.platform == "win32", reason="the stand-in Nx is a script run by its #!")
def test_a_build_the_members_wait_on_that_fails_fails_every_member_unrun(
    tree: Callable[[], Repo], monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    """No journey runs over a program that did not build, and each member says why it failed."""
    repo = tree()
    monkeypatch.setenv("NX_EXIT", "3")

    equal(e2e_session.answer(repo, SESSION, "alpha"), 1)
    equal(e2e_session.answer(repo, SESSION, "beta"), 1)

    said = capsys.readouterr().out
    contains(said, "e2e-session: beta: FAILED: 0 tests")
    contains(said, "`build` of gamma, which the session's journeys wait on, failed with exit 3")


@pytest.mark.skipif(sys.platform == "win32", reason="the stand-in Nx is a script run by its #!")
def test_a_session_stopped_by_one_members_collection_error_fails_every_member(
    tree: Callable[[], Repo], capsys: pytest.CaptureFixture[str]
) -> None:
    """A session that cannot collect stops, so no member's journeys are known to pass."""
    repo = tree()
    (repo.root / "beta" / "tests" / "test_broken.py").write_text("def (:\n", encoding="utf-8")

    equal(e2e_session.answer(repo, SESSION, "alpha"), 1, describing="a member whose files are fine")

    said = capsys.readouterr().out
    contains(
        said, "the session stopped before it could say what every journey did: pytest exited 2"
    )


@pytest.mark.skipif(sys.platform == "win32", reason="the stand-in Nx is a script run by its #!")
def test_a_member_with_no_journey_collected_fails(
    tree: Callable[[], Repo], capsys: pytest.CaptureFixture[str]
) -> None:
    """A directory nothing was collected from is a failure, as pytest's own exit 5 is alone."""
    repo = tree()
    project(repo.root, "delta", tests={})

    equal(e2e_session.answer(repo, Session(SESSION.token, ("alpha", "delta")), "delta"), 1)

    contains(capsys.readouterr().out, "no journey under delta/tests was collected")


def test_a_session_names_its_projects_and_round_trips() -> None:
    """What `gate_tier` exports is what each task reads back."""
    equal(Session.decode(SESSION.encode()), SESSION)
    equal(Session.named({e2e_session.VARIABLE: SESSION.encode()}), SESSION)
    equal(Session.named({}), None, describing="a run naming no session")


@pytest.mark.parametrize(
    "value",
    ["0123456789abcdef", "0123456789abcdef:", "short:alpha", "0123456789abcdef:alpha,;id"],
    ids=["no-projects", "empty-projects", "short-token", "shell-in-a-name"],
)
def test_a_session_in_no_shape_gate_tier_writes_is_refused(value: str) -> None:
    """The variable crosses into every task, so a malformed one is refused, not guessed at."""
    with pytest.raises(SessionError, match=e2e_session.VARIABLE):
        Session.decode(value)


def test_a_session_is_begun_over_two_or_more_journey_projects_only(
    tree: Callable[[], Repo],
) -> None:
    """A project carrying no tag is left out, and one member alone is a session already."""
    repo = tree()

    begun = e2e_session.begun(repo, {"alpha", "beta", "gamma", "nowhere"})
    equal(begun and begun.projects, ("alpha", "beta"), describing="a session over alpha and beta")
    truth(
        begun is not None and e2e_session.TOKEN.match(begun.token) is not None,
        describing=f"the token of {begun}",
    )
    equal(e2e_session.begun(repo, {"alpha", "gamma"}), None, describing="one member alone")


def test_a_task_is_known_by_the_journeys_directory_it_was_asked_to_run(
    tree: Callable[[], Repo],
) -> None:
    """The directory pytest was handed names the member, however it was spelled."""
    repo = tree()

    equal(e2e_session.own_project(repo, ["beta/tests"], repo.root), "beta")
    equal(e2e_session.own_project(repo, ["../tree/alpha/tests/"], repo.root), "alpha")
    equal(e2e_session.own_project(repo, ["gamma"], repo.root), None, describing="no member's")


def test_a_project_the_session_does_not_name_cannot_answer_from_it(
    tree: Callable[[], Repo],
) -> None:
    """Only a member reads the record, so no other project reports another's journeys as its own."""
    with pytest.raises(SessionError, match="`gamma` is not one of the session's projects"):
        e2e_session.answer(tree(), SESSION, "gamma")


@pytest.mark.parametrize(
    ("projects", "naming"),
    [
        (("alpha", "gamma"), "'gamma', which carry no `test-e2e` target tagged"),
        (("alpha", "epsilon"), "journeys directories epsilon/tests are not there"),
    ],
    ids=["untagged", "no-directory"],
)
def test_a_session_over_a_project_with_no_journeys_is_refused_before_anything_runs(
    tree: Callable[[], Repo], tmp_path: Path, projects: tuple[str, ...], naming: str
) -> None:
    """The leader checks every member before it builds or runs anything."""
    repo = tree()
    project(repo.root, "epsilon")

    with pytest.raises(SessionError, match=naming):
        e2e_session.lead(repo, Session(SESSION.token, projects), "alpha")
    equal(asked_of_nx(tmp_path), [], describing="no build asked for")


def test_the_gate_names_one_session_over_the_journey_projects_its_run_reaches(
    tree: Callable[[], Repo],
) -> None:
    """The sweep names every member left on the run's side, and no other target names one."""
    repo = tree()
    (repo.root / "repo-policy.toml").write_text(
        '[repository]\nbase_branch = "main"\n', encoding="utf-8"
    )
    project(repo.root, "zeta", tests={"test_zeta.py": PASSING})
    declared = json.loads((repo.root / "zeta" / "project.json").read_text(encoding="utf-8"))
    declared["tags"].append("side:other")
    (repo.root / "zeta" / "project.json").write_text(json.dumps(declared), encoding="utf-8")

    _, _, swept = gate_tier.planned(repo, "all", ["test-e2e"], {})
    _, _, one_side = gate_tier.planned(
        repo, "all", ["test-e2e"], {gate_tier.PROJECTS_VARIABLE: "!side:other"}
    )
    _, _, linted = gate_tier.planned(repo, "all", ["lint"], {})

    equal(swept and swept.projects, ("alpha", "beta", "zeta"), describing="the sweep's members")
    equal(one_side and one_side.projects, ("alpha", "beta"), describing="the run's side's members")
    equal(linted, None, describing="a run of another target")


def test_the_outcome_hooks_keep_a_failure_over_a_pass_and_write_from_the_reporter_alone(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """A teardown failing after a passed call is a failure, and a worker writes nothing."""
    monkeypatch.setattr(e2e_session, "_REPORTED", {})
    location = ("alpha/tests/test_alpha.py", 1, "test_it")
    for when, outcome in (("setup", "passed"), ("call", "passed"), ("teardown", "failed")):
        e2e_session.pytest_runtest_logreport(
            pytest.TestReport(
                "alpha/tests/test_alpha.py::test_it", location, {}, outcome, None, when
            )
        )
    e2e_session.pytest_runtest_logreport(
        pytest.TestReport(
            "beta/tests/test_beta.py::test_skips", location, {}, "skipped", None, "setup"
        )
    )
    e2e_session.pytest_collectreport(
        pytest.CollectReport("beta/tests/test_broken.py", "failed", "a syntax error", [])
    )
    destination = tmp_path / "outcomes.json"
    monkeypatch.setenv(e2e_session.OUTCOMES_VARIABLE, str(destination))

    e2e_session.pytest_sessionfinish(ended(worker=True))
    truth(not destination.exists(), describing="nothing written from a worker")
    e2e_session.pytest_sessionfinish(ended(worker=False))

    equal(
        json.loads(destination.read_text(encoding="utf-8")),
        {
            "alpha/tests/test_alpha.py::test_it": "failed",
            "beta/tests/test_beta.py::test_skips": "skipped",
            "beta/tests/test_broken.py": "failed",
        },
    )
