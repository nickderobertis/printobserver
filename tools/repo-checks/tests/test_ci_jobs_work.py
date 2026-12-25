"""`ci.yml`'s `lint` and `test` jobs, run step by step, do the whole gate's work once each.

Each job's own `run:` steps are taken from the committed `ci.yml`, with that
job's matrix cell and environment, and run in order under bash in a copy of the
tree, through the real `just` and the real recipes, the real tier selection
(`repo_checks.gate_tier`) and the real tool lookups (`repo_checks tool-version`)
beneath them. Only the programs those recipes launch to build, test, check or
install are doubled — Nx (`bunx`), `bun`, `cargo` and `uv` for everything but the
two modules above, and, because they would reach another host, `pwsh`, `npm`
and `llmlint` — each double recording what it was asked to run. An `nx run-many`
or `nx affected` it was asked becomes the concrete `target:project` tasks the
graph's targets give it.

The reference is what the base branch's whole-graph gate and integration tier
ran on every platform: `just check all` and the integration tier's three
recipes, in the same copy. The copy carries no history, so the affected tier
fails closed to the whole graph, which is the change the line is measured on.
What is held:

* on every platform, `lint` and that platform's `test` job together run every
  unit of the reference, and each exactly once;
* the projects tagged `platform:independent` have their `test` and `test-e2e`
  run in `lint` alone, and every other project's in each `test` job alone;
* no Nx task runs twice in one job, and `lint`'s own steps — the title, the
  builds of every test target the release budget makes, the supply
  chain, the skill install and the judged lint — run there once and in no
  `test` job;
* no timing budget's project (the justfile's `TIMED` tag) is tested beside other
  work: those projects run in an Nx invocation of their own, before the
  end-to-end tier starts, whether or not it starts beside the test tier.

A step dropped or changed, and work omitted or doubled, are each made in a copy
of the workflow and found.
"""

from __future__ import annotations

import json
import os
import re
import sys
from collections import Counter
from collections.abc import Callable, Mapping
from dataclasses import dataclass
from pathlib import Path
from typing import Any, NamedTuple

import pytest
from repo_checks.checks_graph import platform_independent_tag, projects
from repo_checks.expect import equal, truth
from repo_checks.model import Repo
from repo_checks.parsing import jobs_of, load_workflow, steps_of
from repo_checks.shell import run
from treecopy import Closure, copy_tree

CI = ".github/workflows/ci.yml"
#: The jobs whose steps are the gate's two halves: `lint` once, and each
#: platform's `test` cell — the macOS cell being the job `test-macos`.
LINT_JOB = "lint"
TEST_JOB = "test"
MACOS_JOB = "test-macos"
MACOS = "macos-aarch64"

#: The programs doubled, each recording what it was asked to run.
DOUBLED = ("bun", "bunx", "cargo", "uv", "pwsh", "npm", "llmlint")
#: The modules the `uv` double runs rather than records: the tier selection
#: and the tool lookup, which read the tree and launch only doubled programs.
PASSED_THROUGH = (("repo_checks.gate_tier",), ("repo_checks", "tool-version"))
#: The variables the doubles read: where to record, and which job and step ran them.
RECORD, STEP = "CI_WORK_RECORD", "CI_WORK_STEP"
#: The variable a side of the project tag is handed in, as `gate_tier` reads it.
SIDE = "PRINTOBSERVER_GATE_PROJECTS"
#: The variable that has the doubled end-to-end tier's Nx run and the Nx run
#: whose side ends in its value each wait, for at most a minute, until the other
#: has begun: a double finishes at once, so without that nothing one runs beside
#: is seen beside it, and with it two runs started together overlap every time.
HOLD = "CI_WORK_HOLD_E2E"

#: Leaf runs that prepare a runner rather than do the gate's work: every job
#: repeats them for its own runner, so they are recorded and not compared.
PREPARATION = (
    ("bun", "install"),
    ("cargo", "fetch"),
    ("cargo", "install"),
    ("cargo", "llvm-cov", "clean"),
    ("uv", "sync"),
    ("uv", "run", "-q", "coverage", "erase"),
    ("uv", "run", "-q", "python", "-m", "repo_checks", "check-justfile"),
    ("uv", "run", "-q", "python", "-m", "repo_checks", "install-tools"),
    ("uv", "run", "-q", "python", "-m", "repo_checks", "install-hooks"),
    ("uv", "run", "-q", "python", "-m", "release_artifacts", "pinned-files-key"),
    ("uv", "run", "-q", "python", "-m", "release_artifacts", "pinned-files"),
    ("uv", "run", "-q", "python", "-m", "release_artifacts", "release-program-key"),
    ("uv", "run", "-q", "python", "-m", "release_artifacts", "release-program"),
    ("pwsh",),
    # The judged lint's setup: its own install and the harness it judges through.
    ("uv", "tool", "install"),
    ("llmlint", "--version"),
    ("llmlint", "doctor"),
    ("npm", "install"),
)
#: `lint`'s own steps, beside its half of the gate: each runs there once and in
#: no `test` job.
LINT_OWN = (
    ("uv", "run", "-q", "python", "-m", "repo_checks", "pr-title"),
    ("cargo", "deny"),
    ("cargo", "machete"),
    ("uv", "run", "-q", "python", "-m", "repo_checks", "install-gh"),
    ("nx", "test-skill-install"),
    ("llmlint", "validate"),
    ("llmlint", "--diff"),
)
#: The other steps of `lint`'s own: every test target, built as the release pull
#: request's maintenance budget builds them. The whole workspace and no feature
#: named, so nothing may be added to it or left out, and warnings fail it.
WORKSPACE_BUILD = (
    "cargo",
    "llvm-cov",
    "nextest",
    "--workspace",
    "--locked",
    "--no-report",
    "--no-tests=pass",
    "-E",
    "none()",
)
WARNINGS_FAIL = "-D warnings"
#: The variable that budget's two builds differ by, and its value in each: unset,
#: which is the profile's own debug assertions, and off.
ASSERTIONS = "CARGO_PROFILE_DEV_DEBUG_ASSERTIONS"
CONFIGURATIONS = ("", "false")


def workspace_build(assertions: str) -> str:
    """What `work` calls the workspace build of one of the budget's configurations."""
    return " ".join((*WORKSPACE_BUILD, f"[{ASSERTIONS}={assertions}]"))


#: The integration tier's own recipes, as the reference runs them.
INTEGRATION = ("octoprint-up", "test-integration", "octoprint-down")

#: What a copy for these runs carries: the recipes, the policy, the graph, the
#: workflows, the tool packages the recipes put on `PYTHONPATH`, and the one
#: script a step runs.
CLOSURE = Closure(
    (
        "justfile",
        "repo-policy.toml",
        "AGENTS.md",
        "pyproject.toml",
        "release-plz.toml",
        "nx.json",
        "rust-toolchain.toml",
        "**/project.json",
        ".github/workflows/",
        "tools/repo-checks/src/",
        "tools/contract-codegen/src/",
        "tools/release-artifacts/src/",
        "scripts/setup-llmlint.sh",
    )
)

DOUBLE = f"""
import json, os, subprocess, sys, time
name = os.path.splitext(os.path.basename(sys.argv[0]))[0]
argv = sys.argv[1:]
if name == "uv" and argv[:4] == ["run", "-q", "python", "-m"]:
    for module in {PASSED_THROUGH!r}:
        if tuple(argv[4 : 4 + len(module)]) == module:
            sys.exit(subprocess.run([sys.executable, "-m", *argv[4:]]).returncode)
begun = time.monotonic()
hold = os.environ.get({HOLD!r}, "")
role = ""
if hold and name == "bunx":
    if "test-e2e" in argv:
        role = "e2e"
    elif os.environ.get({SIDE!r}, "").endswith(hold):
        role = "timed"
if role:
    with open(os.environ[{RECORD!r}], "a", encoding="utf-8") as record:
        record.write(json.dumps({{"marker": role}}) + "\\n")
    other = "timed" if role == "e2e" else "e2e"
    while time.monotonic() < begun + 60:
        with open(os.environ[{RECORD!r}], encoding="utf-8") as recorded:
            if any(json.loads(line).get("marker") == other for line in recorded if line.strip()):
                break
        time.sleep(0.05)
with open(os.environ[{RECORD!r}], "a", encoding="utf-8") as record:
    record.write(json.dumps({{
        "argv": [name, *argv],
        "step": os.environ.get({STEP!r}, ""),
        "side": os.environ.get({SIDE!r}, ""),
        "rustflags": os.environ.get("RUSTFLAGS", ""),
        "assertions": os.environ.get({ASSERTIONS!r}, ""),
        "begun": begun,
        "ended": time.monotonic(),
    }}) + "\\n")
"""

#: The `${{ }}` expressions a step of these jobs carries, and what each renders
#: to for a pull request: a matrix value, an earlier step's output, the title,
#: and the two credentials, which no run here has.
EXPRESSION = re.compile(r"\$\{\{\s*(?P<inner>.*?)\s*\}\}")


def program(directory: Path, name: str, code: str) -> None:
    """Put a program `name` running the Python `code` in `directory`."""
    written = directory / name
    written.write_text(f"#!{sys.executable}\n{code}", encoding="utf-8")
    written.chmod(0o755)


@dataclass(frozen=True)
class Cell:
    """One job instance to run: the job, and the matrix cell it ran as."""

    job: str
    platform: str
    matrix: Mapping[str, str]


def cells(workflow: dict[str, Any]) -> list[Cell]:
    """`lint`, each `test` cell and the macOS `test` job, as the workflow declares them."""
    jobs = jobs_of(workflow)
    tested = [
        Cell(TEST_JOB, str(entry["id"]), {str(k): str(v) for k, v in entry.items()})
        for entry in jobs[TEST_JOB]["strategy"]["matrix"]["platform"]
    ]
    return [
        Cell(LINT_JOB, "linux-x86_64", {}),
        *tested,
        Cell(MACOS_JOB, MACOS, {"id": MACOS}),
    ]


def render(text: str, cell: Cell, outputs: Mapping[str, Mapping[str, str]]) -> str:
    """`text` with each expression a pull request's run of `cell` gives it rendered.

    Raises:
        AssertionError: On an expression no pull request's run of these jobs carries.
    """

    def value(found: re.Match[str]) -> str:
        inner = found["inner"]
        chosen = re.fullmatch(r"matrix\.platform\.id == '([\w-]+)'", inner)
        if chosen:
            return str(cell.matrix["id"] == chosen[1]).lower()
        if inner.startswith("matrix.platform."):
            return cell.matrix[inner.removeprefix("matrix.platform.")]
        step = re.fullmatch(r"steps\.([\w-]+)\.outputs\.([\w-]+)", inner)
        if step:
            return outputs.get(step[1], {}).get(step[2], "")
        if inner == "github.event.pull_request.title":
            return "ci: run the gate in eight jobs"
        if inner.startswith("secrets.") or inner == "github.token":
            return ""
        msg = f"`{found[0]}` is no expression a pull request's run of `{cell.job}` renders"
        raise AssertionError(msg)

    return EXPRESSION.sub(value, text)


def runs(step: dict[str, Any], failed: bool) -> bool:
    """Whether a step runs on a pull request from this repository, by its own `if:`.

    Raises:
        AssertionError: On a condition a run step of these jobs does not carry.
    """
    match str(step.get("if", "")).strip():
        case "":
            return not failed
        case "always()":
            return True
        case "failure()":
            return failed
        case condition if "env.REAL_PRINTS_STORE" in condition:
            # The real-print store's steps compile nothing, and fetch over the
            # network: `caches.test.mjs` holds them, on the leg that runs them.
            return False
        case condition:
            msg = f"`if: {condition}` is no condition a run step of these jobs carries"
            raise AssertionError(msg)


@dataclass(frozen=True)
class Copy:
    """A copy of the tree with its programs doubled, and the runs made in it."""

    root: Path
    programs: Path

    def environment(self, record: Path, extra: Mapping[str, str]) -> dict[str, str]:
        """What a step runs under: this host's, doubles first, and the pull request's."""
        return {
            # Nothing of the run around this suite: not its base, not its forge
            # context, and not the side of the tag the suite itself was run on.
            **{
                k: v
                for k, v in os.environ.items()
                if not k.startswith(("NX_", "GITHUB_")) and k != SIDE
            },
            "PATH": os.pathsep.join([str(self.programs), os.environ["PATH"]]),
            "HOME": str(self.root.parent / "home"),
            RECORD: str(record),
            "GITHUB_EVENT_NAME": "pull_request",
            "GITHUB_HEAD_REF": "nick/1/ci-work",
            "GITHUB_REPOSITORY": "nickderobertis/printobserver",
            **extra,
        }

    def run_job(self, workflow: dict[str, Any], cell: Cell, record: Path) -> None:
        """Run `cell`'s `run:` steps in order, as a pull request's run does, recording the leaves.

        Raises:
            AssertionError: If a step that runs fails.
        """
        job = jobs_of(workflow)[cell.job]
        outputs: dict[str, dict[str, str]] = {}
        base = {str(k): render(str(v), cell, outputs) for k, v in (job.get("env") or {}).items()}
        failed = False
        for index, step in enumerate(steps_of(job)):
            if "run" not in step or not runs(step, failed):
                continue
            files = {name: record.parent / f"{cell.job}-{index}.{name}" for name in ("out", "env")}
            for path in files.values():
                path.write_text("", encoding="utf-8")
            env = {
                **base,
                **{
                    str(k): render(str(v), cell, outputs)
                    for k, v in (step.get("env") or {}).items()
                },
                "GITHUB_OUTPUT": str(files["out"]),
                "GITHUB_ENV": str(files["env"]),
                "GITHUB_PATH": str(record.parent / f"{cell.job}-{index}.path"),
                STEP: f"{cell.job}:{index}",
            }
            script = render(str(step["run"]), cell, outputs)
            done = run(
                ["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", script],
                cwd=self.root,
                env=self.environment(record, env),
                timeout=600,
            )
            if done.returncode != 0:
                msg = (
                    f"{cell.job} ({cell.platform}) step {index} `{script}` exited "
                    f"{done.returncode}:\n{done.stdout}{done.stderr}"
                )
                raise AssertionError(msg)
            if "id" in step:
                outputs[str(step["id"])] = dict(
                    line.split("=", 1)
                    for line in files["out"].read_text(encoding="utf-8").splitlines()
                    if "=" in line
                )
            for line in files["env"].read_text(encoding="utf-8").splitlines():
                name, _, value = line.partition("=")
                base[name] = value

    def run_recipes(self, record: Path, *recipes: tuple[str, ...]) -> None:
        """Run each recipe through the real `just`, recording the leaves.

        Raises:
            AssertionError: If one fails.
        """
        for recipe in recipes:
            done = run(
                ["just", *recipe],
                cwd=self.root,
                env=self.environment(record, {STEP: " ".join(recipe)}),
                timeout=600,
            )
            if done.returncode != 0:
                said = f"{done.stdout}{done.stderr}"
                msg = f"`just {' '.join(recipe)}` exited {done.returncode}:\n{said}"
                raise AssertionError(msg)


@pytest.fixture(scope="module")
def doubled(tmp_path_factory: pytest.TempPathFactory) -> Callable[[], Copy]:
    """A factory for fresh copies of the tree whose leaf programs are doubled."""
    count = {"n": 0}

    def make() -> Copy:
        count["n"] += 1
        here = tmp_path_factory.mktemp(f"ci-work-{count['n']}")
        programs = here / "programs"
        programs.mkdir()
        (here / "home").mkdir()
        for name in DOUBLED:
            program(programs, name, DOUBLE)
        return Copy(copy_tree(here / "tree", closure=CLOSURE), programs)

    return make


def planned(argv: list[str], graph: Mapping[str, set[str]]) -> list[str]:
    """Each `target:project` task one `nx run-many` or `nx affected` invocation runs."""
    verb = next(word for word in argv if word in {"run-many", "affected"})
    words = iter(argv[argv.index(verb) + 1 :])
    targets: list[str] = []
    excluded: set[str] = set()
    chosen: set[str] | None = None
    for word in words:
        if word in {"-t", "--targets"}:
            for following in words:
                if following.startswith("-"):
                    word = following
                    break
                targets.extend(one for one in following.split(",") if one)
        if word.startswith("--exclude="):
            excluded |= set(word.removeprefix("--exclude=").split(","))
        if word.startswith("--projects="):
            chosen = set(word.removeprefix("--projects=").split(","))
    return [
        f"{target}:{project}"
        for target in targets
        for project, declared in sorted(graph.items())
        if target in declared and project not in excluded and (chosen is None or project in chosen)
    ]


def _tier_free(argv: list[str]) -> str:
    """A leaf run, the tier it was handed written as `<tier>`, so both tiers' runs compare."""
    return " ".join("<tier>" if word in {"affected", "all"} else word for word in argv)


class Unit(NamedTuple):
    """One unit of work a job did: an Nx task or another leaf run, and the side it ran on."""

    name: str
    side: str


class Invocation(NamedTuple):
    """One Nx run a job made: its tasks, and when it began and ended on the host's clock."""

    tasks: tuple[str, ...]
    begun: float
    ended: float


@dataclass(frozen=True)
class Work:
    """The units one job did: Nx tasks and other leaf runs, each with the side it ran on."""

    units: tuple[Unit, ...]
    own: tuple[str, ...]
    integration: tuple[str, ...]
    #: Each Nx invocation, in the order they were recorded.
    invocations: tuple[Invocation, ...] = ()

    @property
    def tasks(self) -> list[str]:
        """Its Nx tasks, each as often as it ran."""
        return [unit for unit, _ in self.units if _task(unit)]


class Leaf(NamedTuple):
    """One run of a doubled program, as its double recorded it."""

    argv: tuple[str, ...]
    #: The job and the index of the step that ran it, `<job>:<index>`.
    step: str
    side: str
    rustflags: str
    #: The value of `ASSERTIONS` it ran under, empty where unset.
    assertions: str
    begun: float
    ended: float


def leaves(record: Path) -> list[Leaf]:
    """Every run recorded in `record`, the markers two held runs leave each other left out."""
    lines = record.read_text(encoding="utf-8").splitlines() if record.exists() else []
    return [
        Leaf(
            argv=tuple(str(word) for word in entry["argv"]),
            step=str(entry["step"]),
            side=str(entry["side"]),
            rustflags=str(entry["rustflags"]),
            assertions=str(entry["assertions"]),
            begun=float(entry["begun"]),
            ended=float(entry["ended"]),
        )
        for entry in map(json.loads, lines)
        if "marker" not in entry
    ]


def work(record: Path, graph: Mapping[str, set[str]]) -> Work:
    """What the leaves recorded in `record` stand for, preparation left out."""
    units: list[Unit] = []
    own: list[str] = []
    integration: list[str] = []
    invocations: list[Invocation] = []
    for leaf in leaves(record):
        argv = list(leaf.argv)
        if any(tuple(argv[: len(one)]) == one for one in PREPARATION):
            continue
        if argv[:2] == ["bunx", "nx"]:
            tasks = planned(argv, graph)
            invocations.append(Invocation(tuple(tasks), leaf.begun, leaf.ended))
            if any(task.startswith("test-skill-install:") for task in tasks):
                own.append("nx test-skill-install")
                continue
            if any(task.startswith("test-integration:") for task in tasks):
                integration.extend(tasks)
            units.extend(Unit(task, leaf.side) for task in tasks)
            continue
        named = next((" ".join(one) for one in LINT_OWN if tuple(argv[: len(one)]) == one), None)
        if named is not None:
            own.append(named)
            continue
        if leaf.argv == WORKSPACE_BUILD and leaf.rustflags == WARNINGS_FAIL:
            own.append(workspace_build(leaf.assertions))
            continue
        if "octoprint_env.py" in " ".join(argv):
            integration.append(_tier_free(argv))
        units.append(Unit(_tier_free(argv), leaf.side))
    return Work(tuple(units), tuple(own), tuple(integration), tuple(invocations))


def _task(unit: str) -> bool:
    """Whether a unit is one project's Nx task, `target:project`, rather than a leaf run."""
    return ":" in unit and " " not in unit


def _partitions(sides: set[str], tag: str) -> bool:
    """Whether `sides` are exactly the two sides of `tag`."""
    return sides == {tag, f"!{tag}"}


def findings(lint: Work, tested: Mapping[str, Work], whole: Work, tag: str) -> list[str]:
    """How the jobs' work differs from the reference's, on any platform."""
    found: list[str] = []
    expected = Counter(unit for unit, _ in whole.units)
    for platform, test in sorted(tested.items()):
        ran: dict[str, list[str]] = {}
        for unit, side in (*lint.units, *test.units):
            ran.setdefault(unit, []).append(side)
        found.extend(
            f"`{unit}` is omitted on {platform}" for unit in sorted(expected.keys() - ran.keys())
        )
        found.extend(
            f"`{unit}` is run on {platform} and is no unit of the reference"
            for unit in sorted(ran.keys() - expected.keys())
        )
        for unit, sides in sorted(ran.items()):
            if unit not in expected:
                continue
            # A project's task is one side's alone, and runs as often as the
            # reference ran it; a report over the projects runs whole, or once
            # over each side of the tag.
            if len(sides) == expected[unit] and (_task(unit) or set(sides) <= {""}):
                continue
            if (
                not _task(unit)
                and len(sides) == 2 * expected[unit]
                and _partitions(set(sides), tag)
            ):
                continue
            found.append(f"`{unit}` is run {len(sides)} times on {platform}: {sorted(sides)}")
    for name, job in (("lint", lint), *((f"test ({p})", t) for p, t in sorted(tested.items()))):
        found.extend(
            f"`{task}` runs {seen} times in {name}"
            for task, seen in sorted(Counter(job.tasks).items())
            if seen > 1
        )
    return found


@dataclass(frozen=True)
class Ran:
    """Every job's work in one copy, the reference's, and the graph they were planned over."""

    lint: Work
    tested: dict[str, Work]
    whole: Work
    graph: dict[str, set[str]]
    tagged: frozenset[str]
    tag: str
    #: The projects carrying the justfile's `TIMED` tag.
    timed: frozenset[str] = frozenset()


def ran_in(copy: Copy) -> Ran:
    """Run every job of the copy's `ci.yml`, and the reference, recording each separately."""
    repo = Repo(copy.root)
    graph = {project.name: set(project.targets) for project in projects(repo)}
    tag = platform_independent_tag(repo)
    tagged = frozenset(project.name for project in projects(repo) if tag in project.tags)
    workflow = load_workflow(copy.root / CI)
    records = copy.root.parent / "records"
    records.mkdir(exist_ok=True)
    lint: Work | None = None
    tested: dict[str, Work] = {}
    for cell in cells(workflow):
        record = records / f"{cell.job}-{cell.platform}.jsonl"
        copy.run_job(workflow, cell, record)
        if cell.job == LINT_JOB:
            lint = work(record, graph)
        else:
            tested[cell.platform] = work(record, graph)
    reference = records / "reference.jsonl"
    copy.run_recipes(reference, ("check", "all"), *((recipe,) for recipe in INTEGRATION))
    truth(lint is not None, describing="the `lint` job run")
    timing = evaluated(copy, "TIMED")
    return Ran(
        lint or Work((), (), ()),
        tested,
        work(reference, graph),
        graph,
        tagged,
        tag,
        frozenset(project.name for project in projects(repo) if timing in project.tags),
    )


def evaluated(copy: Copy, variable: str) -> str:
    """The value the copy's justfile gives `variable` on this host.

    Raises:
        AssertionError: If `just` cannot evaluate it.
    """
    done = run(["just", "--evaluate", variable], cwd=copy.root)
    if done.returncode != 0:
        msg = f"`just --evaluate {variable}` exited {done.returncode}:\n{done.stderr}"
        raise AssertionError(msg)
    return done.stdout.strip()


#: The targets of a timing budget's project that take or read its figure.
MEASURING = ("test", "budgets")


def timing_findings(test: Work, timed: frozenset[str]) -> list[str]:
    """How one job's timing budgets' projects run beside other work, if they do."""
    found: list[str] = []
    e2e = [
        call
        for call in test.invocations
        if any(task.startswith("test-e2e:") for task in call.tasks)
    ]
    for call in test.invocations:
        # Only a measuring task — a test recording the figure, or the check
        # reading it — is a timing budget's run; any other target is not timed.
        measured = [task.split(":", 1) for task in call.tasks if task.split(":", 1)[0] in MEASURING]
        if not {project for _, project in measured} & timed:
            continue
        beside_them = sorted({project for _, project in measured} - timed)
        if beside_them:
            found.append(f"timing projects are tested with {beside_them}")
        found.extend(
            f"timing projects are tested while the end-to-end tier runs: {call.tasks}"
            for tier in e2e
            if tier.begun < call.ended and call.begun < tier.ended
        )
    return found


@pytest.fixture(scope="module")
def committed(doubled: Callable[[], Copy]) -> Ran:
    """The committed workflow's jobs, run once for every assertion over them."""
    return ran_in(doubled())


def test_the_reference_reaches_every_projects_tests_through_the_doubled_nx(committed: Ran) -> None:
    """The comparison is over real work: the whole graph's tests, builds and end-to-end tier."""
    tasks = {unit for unit, _ in committed.whole.units}
    for target in ("test", "build", "test-e2e", "lint", "format-check", "typecheck"):
        truth(
            any(task.startswith(f"{target}:") for task in tasks),
            describing=f"the reference's `{target}` tasks",
        )
    truth(committed.whole.integration, describing="the reference's integration tier")


def test_every_platform_runs_the_whole_gate_and_integration_tier_once(committed: Ran) -> None:
    """With `lint`, each platform's `test` job runs every unit of the reference, each once."""
    equal(
        sorted(committed.tested),
        ["linux-aarch64", "linux-x86_64", MACOS, "windows-aarch64", "windows-x86_64"],
        describing="the platforms a `test` job ran on",
    )
    equal(findings(committed.lint, committed.tested, committed.whole, committed.tag), [])


def test_tagged_projects_are_tested_in_lint_alone_and_every_other_in_each_test_job(
    committed: Ran,
) -> None:
    """`test` and `test-e2e` of a `platform:independent` project run once, in `lint`."""
    truth(committed.tagged, describing="projects carrying the tag")
    for target in ("test", "test-e2e"):
        declared = {name for name, targets in committed.graph.items() if target in targets}
        in_lint = {
            task.split(":", 1)[1] for task in committed.lint.tasks if task.startswith(f"{target}:")
        }
        equal(in_lint, declared & committed.tagged, describing=f"the `{target}` tasks `lint` runs")
        for platform, test in sorted(committed.tested.items()):
            in_test = {
                task.split(":", 1)[1] for task in test.tasks if task.startswith(f"{target}:")
            }
            equal(
                in_test,
                declared - committed.tagged,
                describing=f"the `{target}` tasks `test ({platform})` runs",
            )


def test_lints_own_steps_run_there_once_and_the_integration_tier_in_each_test_job(
    committed: Ran,
) -> None:
    """The title, workspace builds, supply chain, skill install and judged lint in `lint`."""
    equal(
        sorted(committed.lint.own),
        sorted((*(" ".join(one) for one in LINT_OWN), *map(workspace_build, CONFIGURATIONS))),
    )
    equal(committed.lint.integration, (), describing="the integration tier in `lint`")
    for platform, test in sorted(committed.tested.items()):
        equal(test.own, (), describing=f"`lint`'s own steps in `test ({platform})`")
        equal(
            sorted(test.integration),
            sorted(committed.whole.integration),
            describing=f"the integration tier in `test ({platform})`",
        )


def workspace_build_findings(copy: Copy) -> list[str]:
    """How the copy's `lint` job fails to build every test target as the release budget does."""
    workflow = load_workflow(copy.root / CI)
    cell = next(cell for cell in cells(workflow) if cell.job == LINT_JOB)
    record = copy.root.parent / "records" / "lint.jsonl"
    record.parent.mkdir(exist_ok=True)
    copy.run_job(workflow, cell, record)
    builds = [leaf for leaf in leaves(record) if leaf.argv[:3] == WORKSPACE_BUILD[:3]]
    ran = Counter(build.assertions for build in builds)
    found = [
        f"`lint` builds the tests with {ASSERTIONS}={one!r} {ran[one]} times"
        for one in sorted({*CONFIGURATIONS, *ran})
        if ran[one] != (one in CONFIGURATIONS)
    ]
    job = jobs_of(workflow)[LINT_JOB]
    for build in builds:
        if build.argv != WORKSPACE_BUILD:
            found.append(f"`lint` builds another set of tests: {build.argv}")
        if build.rustflags != WARNINGS_FAIL:
            found.append(f"a warning passes the build, under {build.rustflags!r}")
        step = steps_of(job)[int(build.step.split(":")[1])]
        if job.get("continue-on-error") or step.get("continue-on-error"):
            found.append(f"a failure with {ASSERTIONS}={build.assertions!r} passes `lint`")
    return found


def test_lint_builds_every_test_target_as_the_release_budget_does(
    doubled: Callable[[], Copy],
) -> None:
    """What only the release pull request built is built, warnings refused, on every one."""
    equal(workspace_build_findings(doubled()), [])


BUILD_STEP = "      - run: just build-workspace-tests\n"
OTHER_STEP = "      - run: just build-workspace-tests-without-debug-assertions\n"


@pytest.mark.parametrize(
    ("path", "old", "new", "naming"),
    [
        pytest.param(CI, BUILD_STEP, "", f"{ASSERTIONS}='' 0 times", id="ordinary-removed"),
        pytest.param(CI, OTHER_STEP, "", f"{ASSERTIONS}='false' 0 times", id="other-removed"),
        pytest.param(
            "justfile",
            f"{ASSERTIONS}=false just build-workspace-tests",
            "just build-workspace-tests",
            f"{ASSERTIONS}='false' 0 times",
            id="other-built-as-the-ordinary",
        ),
        pytest.param(
            CI,
            BUILD_STEP,
            f"{BUILD_STEP}        continue-on-error: true\n",
            f"{ASSERTIONS}='' passes `lint`",
            id="ordinary-allowed-to-fail",
        ),
        pytest.param(
            CI,
            OTHER_STEP,
            f"{OTHER_STEP}        continue-on-error: true\n",
            f"{ASSERTIONS}='false' passes `lint`",
            id="other-allowed-to-fail",
        ),
        pytest.param(
            "justfile",
            "nextest --workspace --locked",
            "nextest -p printobserver-server --locked",
            "another set of tests",
            id="narrowed-to-one-crate",
        ),
        pytest.param(
            "justfile",
            "nextest --workspace --locked",
            "nextest --workspace --all-features --locked",
            "another set of tests",
            id="given-features",
        ),
        pytest.param(
            "justfile",
            'build-workspace-tests $RUSTFLAGS="-D warnings":',
            "build-workspace-tests:",
            "a warning passes",
            id="passing-warnings",
        ),
    ],
)
def test_the_workspace_build_removed_or_narrowed_is_found(
    doubled: Callable[[], Copy],
    monkeypatch: pytest.MonkeyPatch,
    path: str,
    old: str,
    new: str,
    naming: str,
) -> None:
    """Each way of building less than the release budget does is a finding naming it."""
    for name in ("RUSTFLAGS", ASSERTIONS):
        monkeypatch.delenv(name, raising=False)
    copy = doubled()
    text = (copy.root / path).read_text(encoding="utf-8")
    truth(old in text, describing=f"the committed {path} carrying {old!r}")
    (copy.root / path).write_text(text.replace(old, new, 1), encoding="utf-8")
    said = "\n".join(workspace_build_findings(copy))

    truth(naming in said, describing=f"a finding naming {naming!r} in:\n{said}")


def test_no_timing_budget_is_measured_beside_other_work(committed: Ran) -> None:
    """Each `test` job tests the timing budgets' projects with nothing beside them."""
    truth(committed.timed, describing="projects carrying the justfile's `TIMED` tag")
    for platform, test in sorted(committed.tested.items()):
        asked = {task.split(":", 1)[1] for call in test.invocations for task in call.tasks}
        truth(
            committed.timed <= asked,
            describing=f"`test ({platform})` testing every timing budget's project",
        )
        equal(
            timing_findings(test, committed.timed),
            [],
            describing=f"the timing projects beside other work in `test ({platform})`",
        )


#: The lines of the committed `ci-measured` that test the timing projects alone.
TIMED_FIRST = (
    '    PRINTOBSERVER_GATE_PROJECTS="$PRINTOBSERVER_GATE_PROJECTS,"{{quote(TIMED)}} \\\n'
    "    just test {{quote(tier)}} || status=$?; \\\n"
    '    tested="$PRINTOBSERVER_GATE_PROJECTS,!"{{quote(TIMED)}}; \\\n'
)
#: The lines of the committed `ci-measured` that start the end-to-end tier
#: beside the test tier.
E2E_BESIDE = (
    "    if {{CI_E2E_BESIDE_TESTS}}; then \\\n"
    "    just test-e2e {{quote(tier)}} & e2e=$!; \\\n"
    "    fi; \\\n"
)


@pytest.mark.parametrize(
    ("old", "new", "naming"),
    [
        pytest.param(
            TIMED_FIRST,
            '    tested="$PRINTOBSERVER_GATE_PROJECTS"; \\\n',
            "timing projects are tested with",
            id="tested-with-the-rest",
        ),
        pytest.param(
            TIMED_FIRST + E2E_BESIDE,
            E2E_BESIDE + TIMED_FIRST,
            "while the end-to-end tier runs",
            id="tested-once-the-end-to-end-tier-started",
        ),
    ],
)
def test_a_timing_budget_measured_beside_other_work_is_found(
    doubled: Callable[[], Copy],
    monkeypatch: pytest.MonkeyPatch,
    old: str,
    new: str,
    naming: str,
) -> None:
    """The timing projects tested beside the rest of the test tier, or beside the end-to-end tier.

    One `test` cell is run rather than every job: the defect is in the recipe
    every cell runs, and what is found is that cell's own invocations. The
    doubled end-to-end tier and the timing run each wait until the other has
    begun (`HOLD`), so a timing run started once that tier is running is seen
    beside it every time rather than only when the two starts interleave.
    """
    copy = doubled()
    path = copy.root / "justfile"
    text = path.read_text(encoding="utf-8")
    truth(old in text, describing="the committed `ci-measured` lines the defect edits")
    path.write_text(text.replace(old, new, 1), encoding="utf-8")
    repo = Repo(copy.root)
    graph = {project.name: set(project.targets) for project in projects(repo)}
    timing = evaluated(copy, "TIMED")
    timed = frozenset(project.name for project in projects(repo) if timing in project.tags)
    if E2E_BESIDE in new and evaluated(copy, "CI_E2E_BESIDE_TESTS") != "true":
        pytest.skip("this host's `ci-measured` starts no end-to-end tier beside the test tier")
    if E2E_BESIDE in new:
        monkeypatch.setenv(HOLD, f",{timing}")
    workflow = load_workflow(copy.root / CI)
    cell = next(cell for cell in cells(workflow) if cell.job == TEST_JOB)
    record = copy.root.parent / "records" / f"{cell.job}-{cell.platform}.jsonl"
    record.parent.mkdir(exist_ok=True)
    copy.run_job(workflow, cell, record)
    said = "\n".join(timing_findings(work(record, graph), timed))

    truth(naming in said, describing=f"a finding naming {naming!r} in:\n{said}")


def broken(copy: Copy, old: str, new: str) -> Ran:
    """The jobs' work with one passage of the copy's `ci.yml` replaced, every copy of it."""
    path = copy.root / CI
    text = path.read_text(encoding="utf-8")
    truth(old in text, describing=f"the committed ci.yml carrying {old!r}")
    path.write_text(text.replace(old, new), encoding="utf-8")
    return ran_in(copy)


@pytest.mark.parametrize(
    ("old", "new", "naming"),
    [
        pytest.param(
            "      - run: just ci-lint\n",
            "",
            "`format-check:repo-checks` is omitted on linux-x86_64",
            id="the-lint-half-dropped",
        ),
        pytest.param(
            "      - run: just ci-test\n",
            "      - run: just ci-lint\n",
            "is run 2 times",
            id="the-test-half-changed-to-the-lint-half",
        ),
        pytest.param(
            "      - run: just ci-test\n",
            "      - run: just ci-test\n      - run: just ci-test\n",
            "runs 2 times in test",
            id="the-test-half-doubled",
        ),
    ],
)
def test_a_step_dropped_changed_or_doubled_is_found(
    doubled: Callable[[], Copy], old: str, new: str, naming: str
) -> None:
    """Each defect, made in a copy of the workflow, is a finding naming the work it moved."""
    ran = broken(doubled(), old, new)
    said = "\n".join(findings(ran.lint, ran.tested, ran.whole, ran.tag))

    truth(naming in said, describing=f"a finding naming {naming!r} in:\n{said}")


def test_the_integration_tier_dropped_from_the_test_half_is_found(
    doubled: Callable[[], Copy],
) -> None:
    """The `test` jobs run the tier from `just ci-test`; a recipe that stops running it is found."""
    copy = doubled()
    path = copy.root / "justfile"
    text = path.read_text(encoding="utf-8")
    tier = "then just ci-integration & integrated"
    truth(tier in text, describing="the committed `ci-measured` starting the tier")
    path.write_text(text.replace(tier, "then true & integrated", 1), encoding="utf-8")
    ran = ran_in(copy)
    said = "\n".join(findings(ran.lint, ran.tested, ran.whole, ran.tag))

    truth("`test-integration:" in said, describing=f"a finding naming the tier in:\n{said}")


#: The two halves' own lines of the committed justfile.
LINT_HALF = "    just ci-measured {{quote(PLATFORM_INDEPENDENT)}} lint {{quote(tier)}}\n"
TEST_HALF = (
    '    just ci-measured {{quote(PLATFORM_DEPENDENT)}} "${PRINTOBSERVER_PLATFORM:-host}" '
    "{{quote(tier)}} true\n"
)


@pytest.mark.parametrize(
    ("old", "new", "naming"),
    [
        pytest.param(
            TEST_HALF,
            TEST_HALF + LINT_HALF,
            "`test-e2e:repo-e2e-independent` is run 2 times on linux-x86_64",
            id="run-per-platform",
        ),
        pytest.param(
            LINT_HALF,
            "",
            "`test-e2e:repo-e2e-independent` is omitted on linux-x86_64",
            id="run-nowhere",
        ),
    ],
)
def test_a_tagged_projects_end_to_end_run_per_platform_or_nowhere_is_found(
    doubled: Callable[[], Copy], old: str, new: str, naming: str
) -> None:
    """The tagged end-to-end tier moved into the `test` jobs, or out of `lint`, is found."""
    copy = doubled()
    path = copy.root / "justfile"
    text = path.read_text(encoding="utf-8")
    truth(old in text, describing="the committed half of the gate the defect edits")
    path.write_text(text.replace(old, new, 1), encoding="utf-8")
    ran = ran_in(copy)
    said = "\n".join(findings(ran.lint, ran.tested, ran.whole, ran.tag))

    truth(naming in said, describing=f"a finding naming {naming!r} in:\n{said}")


WARM = ".github/workflows/warm.yml"
#: The targets whose tasks compile what a cache keeps.
COMPILING = ("test", "build", "lint")


def compiled(work: Work, targets: tuple[str, ...] = COMPILING) -> set[str]:
    """The tasks of `targets` a job ran."""
    return {task for task in work.tasks if task.split(":", 1)[0] in targets}


@pytest.fixture(scope="module")
def warmed(doubled: Callable[[], Copy]) -> dict[str, Work]:
    """Each committed `warm.yml` leg's work, run step by step as a push to `main` runs it."""
    copy = doubled()
    repo = Repo(copy.root)
    graph = {project.name: set(project.targets) for project in projects(repo)}
    workflow = load_workflow(copy.root / WARM)
    records = copy.root.parent / "records"
    records.mkdir(exist_ok=True)
    legs: dict[str, Work] = {}
    for entry in jobs_of(workflow)["warm"]["strategy"]["matrix"]["platform"]:
        cell = Cell("warm", str(entry["id"]), {str(k): str(v) for k, v in entry.items()})
        record = records / f"warm-{cell.platform}.jsonl"
        copy.run_job(workflow, cell, record)
        legs[cell.platform] = work(record, graph)
    return legs


#: The target that compiles a Rust project's printer integration tier, and runs none of it.
COMPILE_INTEGRATION = "compile-integration"
#: How a Rust project's integration tier, and the target compiling it, run nextest.
NEXTEST_RUN = "cargo nextest run "
#: Where a tier's command stops naming what is built and starts naming what is run.
RUN_ONLY = " --no-fail-fast"


def compiled_integration_projects() -> set[str]:
    """The committed projects whose integration tier is a nextest run: what a warm leg compiles."""
    return {
        project.name
        for project in projects(Repo(Path(__file__).resolve().parents[3]))
        if str(project.targets.get("test-integration", {}).get("command", "")).startswith(
            NEXTEST_RUN
        )
    }


def test_each_rust_integration_tier_is_compiled_as_it_is_built() -> None:
    """A project's `compile-integration` builds exactly what its `test-integration` builds.

    The tier's command up to `--no-fail-fast` names the package, features and
    profile it is built with; the target compiling it is that, with `--no-run`.
    One drifting from the other warms a cache the tier then compiles past.
    """
    committed = {
        project.name: project for project in projects(Repo(Path(__file__).resolve().parents[3]))
    }
    names = compiled_integration_projects()
    truth(names, describing="the Rust projects carrying a printer integration tier")
    for name in sorted(names):
        targets = committed[name].targets
        tier = str(targets["test-integration"]["command"])
        truth(RUN_ONLY in tier, describing=f"{name}'s tier naming where its run options start")
        equal(
            targets.get(COMPILE_INTEGRATION, {}).get("command"),
            tier.split(RUN_ONLY, 1)[0] + " --no-run",
            describing=f"{name}'s `{COMPILE_INTEGRATION}`, its tier's build with --no-run",
        )


def test_each_warm_leg_compiles_what_its_platforms_jobs_compile(
    committed: Ran, warmed: dict[str, Work]
) -> None:
    """A leg runs its `test` cell's test and build tasks, and Linux's the `lint` job's lints too.

    What a cache keeps is what the tasks writing it compiled, so a leg running
    the same tasks as the job restoring its cache fills that cache with what
    the job compiles; the release build the end-to-end tier's install journeys
    make is warmed beside them, and so are the printer integration tier's test
    binaries, compiled and not run — `printobserver`'s under its own
    `integration` profile, which nothing else builds.
    """
    equal(
        sorted(warmed),
        sorted(platform for platform in committed.tested if platform != MACOS),
        describing="the platforms a leg warms: every `test` cell's",
    )
    for platform, leg in sorted(warmed.items()):
        equal(
            compiled(leg, ("test", "build")),
            compiled(committed.tested[platform], ("test", "build")),
            describing=f"the test and build tasks `warm ({platform})` compiles",
        )
        lints = compiled(committed.lint, ("lint",)) if platform == "linux-x86_64" else set()
        equal(compiled(leg, ("lint",)), lints, describing=f"the lints `warm ({platform})` runs")
        equal(
            sorted(leg.own),
            sorted(map(workspace_build, CONFIGURATIONS)) if platform == "linux-x86_64" else [],
            describing=f"`warm ({platform})` building the tests as the `lint` job does",
        )
        truth(
            "cargo build --release --locked -p printobserver" in {unit.name for unit in leg.units},
            describing=f"`warm ({platform})` building the install journeys' release program",
        )
        equal(
            compiled(leg, (COMPILE_INTEGRATION,)),
            {f"{COMPILE_INTEGRATION}:{name}" for name in compiled_integration_projects()},
            describing=f"the integration tier's test binaries `warm ({platform})` compiles",
        )
        equal(
            leg.integration,
            (),
            describing=f"the printer integration tier `warm ({platform})` runs",
        )
