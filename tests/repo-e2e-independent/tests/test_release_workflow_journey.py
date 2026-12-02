"""The committed release workflow, run: what its wiring schedules and what it skips.

`test_release_gating_journey.py` proves the answer reader and the check that
reads the workflow. Neither proves the workflow's own scheduling — that a
drafting failure leaves the publishing job free to run, that an empty answer
skips the artifact build and the artifact publish and a non-empty one does not
— because that is decided by the forge's rules over the workflow's text. So
these journeys run the committed workflow under those rules (`actions.py`),
in a copy of the tree, substituting only what reaches outside this host:

  * `release-plz`, which would reach a forge and a registry, is a stand-in
    whose `release-pr` fails the way the wedged one did and whose `release`
    answers whatever the journey says was released — and only when asked
    with `--output json`, as the real one does. It answers `--version` with
    the release `repo-policy.toml` holds, because the workflow's own
    `just install-tools release-plz` step asks a `release-plz` on PATH which
    release it is: answering the held one is what makes that step decide
    nothing needs installing, so no journey run downloads an archive and
    every run takes the same path whether or not the host has release-plz;
  * `just bootstrap`, `just build-artifacts` and `just publish-artifacts` are
    recorded rather than run, because the question is whether the build and
    the publish are REACHED, and building the workspace in release mode
    twice over to answer it would prove nothing more. Every other recipe —
    `just release-answer` above all — is the real one over the copy.

Each defect the gating rule refuses is then run rather than read: the
publishing job chained behind drafting publishes nothing whatever was cut, and
a downstream job with its gate removed runs on a push that cut nothing.

Its last job, which keeps the one `release-broken` issue, is run the same way:
the real `just release-broken` and `just release-mended` against a stand-in of
GitHub's issues API (`release_artifacts.issues_standin`), which every run of a
sequence shares — so a first failing push opens the issue, a second comments
on it and a succeeding one closes it, each naming its own run.

The workflow's second shape is run the same way. The copy is a git repository
already, and its commit is tagged `v<X>` where `X` is its own workspace version,
so `just release-dispatched` runs for real against a real tag: a dispatch
naming it builds and publishes, one naming a tag the copy does not carry or a
tag over the wrong tree fails at `release` with nothing after it reached, and
the record a dispatch uploads is what the install-path workflow — run under a
`workflow_run` event over the same artifact store — resolves the version from.
"""

# `assert` is how pytest states an assertion and how it produces the failure
# message a reader acts on; suppressions.toml carries the reason.

from __future__ import annotations

import json
import shutil
import sys
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

import pytest
from actions import ArtifactStore, Event, Result, Runner, WorkflowRun
from journey import REPO_ROOT, GateCopy, clean_environment
from release_artifacts import targets
from release_artifacts.arming import ARM, DRAFTED_SAMPLE, SQUASH_BODY
from release_artifacts.arming import repository as declared_repository
from release_artifacts.issues_standin import IssuesForge
from release_artifacts.publishing import PRINTOBSERVER_PUBLISH_VERSION
from release_artifacts.registries import (
    PRINTOBSERVER_PROOF_VERSION,
    RELEASE_ANSWER_SAMPLE,
    RELEASED_FIELD,
    VERSION_FIELD,
    Token,
)
from release_artifacts.tracking import LABEL
from repo_checks.expect import absent, contains, equal, truth
from repo_checks.model import Repo, toolchain_tools
from repo_checks.shell import run as shell_run

WORKFLOW = ".github/workflows/release-plz.yml"
PROOF_WORKFLOW = ".github/workflows/install-path.yml"

#: The jobs, by the key the committed workflow gives each.
DRAFTING = "release-pr"
PUBLISHING = "release"
ARTIFACTS = "artifacts"
PUBLISH = "publish"
REPORTING = "release-health"

#: The repository the forge hands every step as `GITHUB_REPOSITORY`, as this
#: repository's policy declares it, and the forge's own address.
OURS = declared_repository(Repo(REPO_ROOT))
REPOSITORY = f"{OURS.owner}/{OURS.name}"
SERVER = "https://github.com"

#: The token the runner hands a step for `github.token`, which is the one the
#: stand-in of GitHub's API takes. Read off the runner's own `github` context.
RUN_TOKEN = Token(str(Event().github("").get("token")))

#: The install-path workflow's jobs a journey drives: the one resolving the
#: version, and the three proving a route with it. The three installing a route
#: are left out by name, because their steps reach the real registries.
RESOLVE = "resolve"
PROVING = (
    "prove-registry-pypi",
    "prove-registry-npm",
    "prove-registry-script",
    "prove-registry-client-rust",
    "prove-registry-client-python",
    "prove-registry-client-node",
)

#: What the release's macOS build cell proves before anything is published:
#: the built artifacts installed and run, and the launchd service loaded. The
#: first needs the release build this journey records rather than makes, and
#: the second a launchd; `tools/release-artifacts/tests/program/test_built.py` runs the
#: first over a real build and `test_prove_service_journey.py` the second
#: against the launchd stand-in. Here the question is only where they run.
PROVING_BUILT = ("prove-built-artifacts", "prove-built-service")

#: The recipes the two downstream jobs run, recorded rather than run — and the
#: six registry proofs, which would otherwise read the real registries.
# llmlint: ignore[e2e_not_mocked, tests_mirror_real_usage] suppressions.toml has the reason.
RECORDED = ("bootstrap", "build-artifacts", "publish-artifacts", *PROVING, *PROVING_BUILT)


def cells(job: str) -> int:
    """How many platform cells one job of the proof workflow carries.

    Read off the committed matrix rather than counted here: the supported-
    platform list is what that matrix is derived from, and a number written
    here would be a second copy of it.
    """
    from repo_checks.parsing import jobs_of, load_workflow

    matrix = jobs_of(load_workflow(REPO_ROOT / PROOF_WORKFLOW))[job]["strategy"]["matrix"]
    return len(matrix["platform"])


#: What `repo-policy.toml` declares the record crosses between the two
#: workflows as. Read rather than restated: it is what `just check-repo` holds
#: both workflows to.
RECORD_ARTIFACT = str(Repo(REPO_ROOT).policy["release"]["record_artifact"])

#: The release `repo-policy.toml` holds the release program at, which is what
#: the stand-in answers `--version` with. Read rather than restated, so that a
#: bump of the held release does not leave the stand-in claiming the old one and
#: the workflow's install step replacing it.
HELD_RELEASE_PLZ = next(
    tool.version
    for tool in toolchain_tools(Repo(REPO_ROOT))
    if tool.command == "release-plz" and tool.version is not None
)

#: A version no tree of this repository declares, tagged at the copy's commit
#: for the dispatch that names an existing tag over the wrong tree.
MISMATCHED = "9.9.9"

#: The two boundaries a journey reads the inputs of.
CHECKOUT = "actions/checkout@"
DOWNLOAD = "actions/download-artifact@"

#: The edits that put each defect the `release-gating` rule refuses back.
CHAINED_BEHIND_DRAFTING = (
    "  release:\n    name: release\n",
    "  release:\n    name: release\n    needs: release-pr\n",
)
NO_ANSWER_ASKED_FOR = ("release --backend github --output json > ", "release --backend github > ")
ARTIFACTS_UNGATED = (
    "    if: needs.release.outputs.released != ''\n    strategy:\n",
    "    strategy:\n",
)
PUBLISH_UNGATED = (
    "    needs: [release, artifacts]\n    if: needs.release.outputs.released != ''\n",
    "    needs: [release, artifacts]\n",
)

#: The edit that puts back the defect the `release-tracking` rule refuses: a
#: reporting job without `always()`, which the forge skips on exactly the run
#: it exists for.
REPORTING_WITHOUT_ALWAYS = (
    "    if: always() && github.ref == 'refs/heads/main'\n",
    "    if: github.ref == 'refs/heads/main'\n",
)

# llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
RELEASE_PLZ_STANDIN = """#!/bin/sh
printf '%s\\n' "$*" >> "$RELEASE_PLZ_STANDIN_RECORD"
case "$1" in
  --version)
    # llmlint: ignore[e2e_not_mocked, tests_mirror_real_usage] suppressions.toml has the reason.
    echo "release-plz $RELEASE_PLZ_STANDIN_VERSION"
    exit 0
    ;;
  release-pr)
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    if [ -n "${RELEASE_PLZ_STANDIN_DRAFTED:-}" ]; then
      previous=""
      for argument in "$@"; do
        if [ "$previous" = "--output" ] || [ "$previous" = "-o" ]; then
          # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
          if [ "$argument" = "json" ]; then cat "$RELEASE_PLZ_STANDIN_DRAFTED"; fi
        fi
        previous="$argument"
      done
      exit 0
    fi
    echo "ERROR failed to determine next versions: package \\`printobserver-sdk\\` not found" \\
      "in the registry, but the git tag v0.1.0 exists" >&2
    exit 1
    ;;
  release)
    previous=""
    for argument in "$@"; do
      if [ "$previous" = "--output" ] || [ "$previous" = "-o" ]; then
        if [ "$argument" = "json" ]; then cat "$RELEASE_PLZ_STANDIN_ANSWER"; fi
      fi
      previous="$argument"
    done
    exit 0
    ;;
  *)
    echo "stand-in release-plz: not asked for: $*" >&2
    exit 64
    ;;
esac
"""

# llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
JUST_STANDIN = """#!/bin/sh
# The real `just`, except for the recipes RELEASE_STANDIN_RECORDED names, which
# are written to RELEASE_STANDIN_RECORD instead of run — each with the version
# the publish recipe and the route proofs were handed, so a journey can say
# which version a run would have published or proven.
for recorded in $RELEASE_STANDIN_RECORDED; do
  if [ "$1" = "$recorded" ]; then
    printf '%s\\t%s\\t%s\\n' "$1" "${PRINTOBSERVER_PUBLISH_VERSION:-}" \\
      "${PRINTOBSERVER_PROOF_VERSION:-}" >> "$RELEASE_STANDIN_RECORD"
    exit 0
  fi
done
exec "$RELEASE_STANDIN_REAL_JUST" "$@"
"""


# llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
GH_STANDIN = """import json
import os
import sys

# llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
with open(os.environ["GH_STANDIN_RECORD"], "a", encoding="utf-8") as record:
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    record.write(json.dumps({"argv": sys.argv[1:], "token": os.environ.get("GH_TOKEN", "")}))
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    record.write("\\n")
# llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
refusal = os.environ.get("GH_STANDIN_REFUSAL", "")
# llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
if refusal:
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    print(refusal, file=sys.stderr)
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    raise SystemExit(1)
"""


def gh_stand_in(directory: Path) -> None:
    """Put the `gh` stand-in in `directory`, runnable by name on this host.

    A POSIX host runs it by its interpreter line. A Windows host finds a
    program by its suffix, so there it is a `.cmd` handing the code beside it
    to this interpreter: `gh` is asked for by a Python program there, which
    resolves a name through `PATHEXT`, and an extensionless script is one it
    would pass over for the runner's own `gh.exe`.
    """
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    if sys.platform == "win32":
        # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
        (directory / "gh.py").write_text(GH_STANDIN, encoding="utf-8")
        # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
        launcher = f'@"{sys.executable}" "%~dp0gh.py" %*\r\n'
        # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
        (directory / "gh.cmd").write_text(launcher, encoding="utf-8")
        return
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    program = directory / "gh"
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    program.write_text(f"#!{sys.executable}\n{GH_STANDIN}", encoding="utf-8")
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    program.chmod(0o755)


@dataclass(frozen=True, slots=True)
class Armed:
    """One invocation of the forge's CLI: what it was asked, under which token."""

    argv: list[str]
    token: str


@dataclass(frozen=True, slots=True)
class Recorded:
    """One recorded recipe: its name, and the versions it was handed."""

    recipe: str
    publish_version: str
    proof_version: str


@dataclass(frozen=True, slots=True)
class Driven:
    """One workflow run over a copy, and everything the stand-ins recorded of it."""

    run: WorkflowRun
    copy: GateCopy
    #: The store the run's artifacts went to, keyed by `run_id`.
    store: ArtifactStore
    run_id: str
    #: Every recorded recipe, in the order reached.
    recorded: list[Recorded]
    #: Every invocation of the release program, as its argument list.
    invoked: list[str]
    #: Every invocation of the forge's CLI, in order.
    armed: list[Armed] = field(default_factory=list)
    #: The stand-in of GitHub's issues API the run spoke to.
    tracker: IssuesForge | None = None

    @property
    def reached(self) -> list[str]:
        """The recorded recipes' names, in order."""
        return [entry.recipe for entry in self.recorded]

    def handed(self, recipe: str) -> list[Recorded]:
        """Every record of one recipe."""
        return [entry for entry in self.recorded if entry.recipe == recipe]


def answer(*versions: str) -> str:
    """What `release-plz release --output json` answers having released `versions`."""
    recorded = json.loads((REPO_ROOT / RELEASE_ANSWER_SAMPLE).read_text(encoding="utf-8"))
    entry = recorded["releases"][0]
    return json.dumps(
        {
            "releases": [
                {**entry, "package_name": f"printobserver-{index}", "tag": f"v{v}", "version": v}
                for index, v in enumerate(versions)
            ]
        }
    )


def tagged(copy: GateCopy, *, mismatched: bool = True) -> str:
    """Tag the copy's commit as release automation tagged its own version's release.

    Answers that version, `X`: the copy's workspace's own, so that the tag
    names the tree it is at. `v9.9.9` is tagged beside it unless `mismatched`
    is off, for the dispatch that names an existing tag whose tree is another
    release's — and a push-shaped run reading the version off the tag at its
    commit needs that commit under one tag alone.
    """
    version = targets.workspace(copy.root)["version"]
    tags = [f"v{version}", f"v{MISMATCHED}"] if mismatched else [f"v{version}"]
    for tag in tags:
        shell_run(["git", "tag", tag], cwd=copy.root, check=True)
    return version


def head(copy: GateCopy) -> str:
    """The commit the copy is at."""
    return shell_run(["git", "rev-parse", "HEAD"], cwd=copy.root, check=True).stdout.strip()


# llmlint: ignore[tests_mirror_real_usage, e2e_not_mocked] suppressions.toml has the reasons.
def driven(
    copy: GateCopy,
    tmp_path: Path,
    workflow: str,
    *,
    answered: str = "",
    event: Event | None = None,
    store: ArtifactStore | None = None,
    run_id: str = "1",
    only: set[str] | None = None,
    drafted: str = "",
    refusal: str = "",
    tracker: IssuesForge | None = None,
) -> Driven:
    """Run one committed workflow over `copy` under `event`, the stand-ins first on the PATH.

    `answered` is what the release program answers it released, where the run
    asks it; `store` is the artifact store the run shares with another, or one
    of its own. `drafted` is what its drafting answers it opened or refreshed —
    where it is empty, drafting fails as the wedged one did — and `refusal` is
    what the forge's CLI says refusing to arm a pull request, where it refuses.
    `tracker` is the stand-in of GitHub's issues API the run speaks to — one a
    sequence of runs shares, or one of this run's own.
    """
    stand_ins = tmp_path / f"stand-ins-{run_id}"
    stand_ins.mkdir()
    for name, text in (("release-plz", RELEASE_PLZ_STANDIN), ("just", JUST_STANDIN)):
        program = stand_ins / name
        program.write_text(text, encoding="utf-8")
        program.chmod(0o755)
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    gh_stand_in(stand_ins)
    answer_file = stand_ins / "answer.json"
    answer_file.write_text(answered, encoding="utf-8")
    drafted_file = stand_ins / "drafted.json"
    drafted_file.write_text(drafted, encoding="utf-8")
    armings = stand_ins / "armed"
    armings.touch()
    record = stand_ins / "reached"
    record.touch()
    invocations = stand_ins / "invoked"
    invocations.touch()
    real_just = shutil.which("just")
    truth(real_just is not None, describing="`just` to be on the PATH")
    store = store or ArtifactStore(tmp_path / "store")
    owned = tracker is None
    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    tracker = tracker or IssuesForge(REPOSITORY, RUN_TOKEN)

    runner = Runner(
        copy.root / workflow,
        copy.root,
        path_first=stand_ins,
        env=clean_environment(
            UV_PROJECT_ENVIRONMENT=str(copy.shared_venv),
            RELEASE_PLZ_STANDIN_ANSWER=str(answer_file),
            RELEASE_PLZ_STANDIN_RECORD=str(invocations),
            # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
            RELEASE_PLZ_STANDIN_DRAFTED=str(drafted_file) if drafted else "",
            # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
            GH_STANDIN_RECORD=str(armings),
            # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
            GH_STANDIN_REFUSAL=refusal,
            # llmlint: ignore[e2e_not_mocked, tests_mirror_real_usage] see suppressions.toml.
            RELEASE_PLZ_STANDIN_VERSION=HELD_RELEASE_PLZ,
            RELEASE_STANDIN_RECORD=str(record),
            RELEASE_STANDIN_RECORDED=" ".join(RECORDED),
            RELEASE_STANDIN_REAL_JUST=str(real_just),
            # What the forge hands every step, the API pointed at the stand-in.
            GITHUB_API_URL=tracker.api,
            GITHUB_REPOSITORY=REPOSITORY,
            GITHUB_SERVER_URL=SERVER,
        ),
        event=event,
        artifacts=store,
        run_id=run_id,
    )
    try:
        run = runner.run(only)
    finally:
        if owned:
            tracker.stop()
    recorded = [
        Recorded(*line.split("\t"))
        for line in record.read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    invoked = [line for line in invocations.read_text(encoding="utf-8").splitlines() if line]
    armed = [
        Armed(**json.loads(line))
        for line in armings.read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]
    return Driven(run, copy, store, run_id, recorded, invoked, armed, tracker)


def released(
    gate_copy: Callable[..., GateCopy],
    tmp_path: Path,
    answered: str,
    *edits: tuple[str, str],
) -> tuple[WorkflowRun, list[str]]:
    """Run the release workflow on a push over a copy carrying `edits`.

    Returns the run, and the downstream recipes that were reached, in order.
    """
    copy = gate_copy()
    for old, new in edits:
        copy.edit(WORKFLOW, old, new)
    done = driven(copy, tmp_path, WORKFLOW, answered=answered)
    return done.run, done.reached


def dispatched(
    gate_copy: Callable[..., GateCopy],
    tmp_path: Path,
    tag: str = "",
    *,
    run_id: str = "1",
    ref: str = "refs/heads/main",
) -> tuple[Driven, str]:
    """Run the release workflow dispatched with `tag` on `ref`, over a copy tagged at its version.

    `tag` names the copy's own tag, `v<X>`, when empty. Returns the run and
    the copy's version, `X`.
    """
    copy = gate_copy()
    version = tagged(copy)
    event = Event("workflow_dispatch", inputs={"tag": tag or f"v{version}"}, ref=ref)
    return driven(copy, tmp_path, WORKFLOW, event=event, run_id=run_id), version


def proof_after(
    done: Driven, tmp_path: Path, *, event: str, run_id: str, head_sha: str = ""
) -> Driven:
    """Run the install-path workflow as the forge runs it after `done` finished.

    Under a `workflow_run` event whose `event` is what fired `done`, whose
    `id` is `done`'s, and over the same artifact store — which is the seam the
    record crosses. The route-installing jobs are left out by name.
    """
    triggered = Event(
        "workflow_run",
        workflow_run={"event": event, "id": done.run_id, "head_sha": head_sha or head(done.copy)},
    )
    return driven(
        done.copy,
        tmp_path,
        PROOF_WORKFLOW,
        event=triggered,
        store=done.store,
        run_id=run_id,
        only={RESOLVE, *PROVING},
    )


def results(run: WorkflowRun) -> dict[str, str]:
    """Every job's result, as the forge would report the run."""
    return {name: str(job.result) for name, job in run.jobs.items()}


def test_a_drafting_failure_does_not_stop_a_cut_release_from_reaching_its_artifacts(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """Drafting fails, publishing runs, and a non-empty answer reaches the build and the publish."""
    run, reached = released(gate_copy, tmp_path, answer("0.4.0", "0.4.0"))

    equal(
        results(run),
        {
            DRAFTING: Result.FAILURE,
            PUBLISHING: Result.SUCCESS,
            ARTIFACTS: Result.SUCCESS,
            PUBLISH: Result.SUCCESS,
            REPORTING: Result.SUCCESS,
        },
        describing="what the forge would report each job as",
    )
    equal(
        run.jobs[PUBLISHING].outputs, {"released": "v0.4.0"}, describing="what `release` published"
    )
    contains(
        run.commands(PUBLISHING),
        'just release-answer "$RUNNER_TEMP/released.json" >> "$GITHUB_OUTPUT"',
    )
    equal(reached.count("publish-artifacts"), 1, describing=f"the publishes reached: {reached}")
    truth(reached.count("build-artifacts") >= 1, describing=f"the builds reached: {reached}")
    # The macOS cell, and only it, proves what it built — before the publish.
    for proving in PROVING_BUILT:
        equal(reached.count(proving), 1, describing=f"the `{proving}` runs reached: {reached}")
        truth(
            reached.index(proving) < reached.index("publish-artifacts"),
            describing=f"`{proving}` reached before the publish: {reached}",
        )


def test_a_push_runs_nothing_of_the_dispatched_shape(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """The dispatched shape adds no step to a push: no verification, no record, no version."""
    copy = gate_copy()
    tagged(copy)

    done = driven(copy, tmp_path, WORKFLOW, answered=answer("0.4.0"))

    equal(done.run.result(PUBLISH), Result.SUCCESS, describing="the publish on a push")
    absent(
        done.run.commands(PUBLISHING),
        'just release-dispatched "$TAG" . "$RUNNER_TEMP/dispatched-release/version" "$REF" '
        '>> "$GITHUB_OUTPUT"',
        describing="the verifying step, which a push must not run",
    )
    equal(done.store.names(done.run_id), [], describing="what a push uploaded to the store")
    equal(
        [entry.publish_version for entry in done.handed("publish-artifacts")],
        [""],
        describing=f"the {PRINTOBSERVER_PUBLISH_VERSION} a push hands the publisher",
    )
    equal(
        done.run.jobs[ARTIFACTS].boundary(CHECKOUT).given.get("ref"),
        "",
        describing="the ref a push's build checks out: the run's own commit",
    )
    truth(
        any(line.startswith("release ") for line in done.invoked),
        describing=f"the release program to have been invoked on a push: {done.invoked}",
    )


def test_a_push_that_cut_nothing_builds_and_publishes_nothing(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """Publishing succeeds having released nothing, and the two jobs after it are skipped."""
    run, reached = released(gate_copy, tmp_path, answer())

    equal(
        results(run),
        {
            DRAFTING: Result.FAILURE,
            PUBLISHING: Result.SUCCESS,
            ARTIFACTS: Result.SKIPPED,
            PUBLISH: Result.SKIPPED,
            REPORTING: Result.SUCCESS,
        },
        describing="what the forge would report each job as",
    )
    equal(run.jobs[PUBLISHING].outputs, {"released": ""}, describing="what `release` published")
    equal(reached, [], describing="the downstream recipes reached on a push that cut nothing")


def test_a_release_step_that_is_not_asked_for_its_answer_fails_rather_than_skipping(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """Without `--output json` the answer file is empty, and the reader fails the job by name."""
    run, reached = released(gate_copy, tmp_path, answer("0.4.0"), NO_ANSWER_ASKED_FOR)

    equal(run.result(PUBLISHING), Result.FAILURE, describing="the publishing job's result")
    contains(run.jobs[PUBLISHING].steps[-1].output, "not JSON", describing="what failed it")
    equal(run.result(ARTIFACTS), Result.SKIPPED, describing="the build's result")
    equal(run.result(PUBLISH), Result.SKIPPED, describing="the publish's result")
    equal(reached, [], describing="the downstream recipes reached")


def test_a_publishing_job_chained_behind_drafting_publishes_nothing_whatever_was_cut(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """The state this repair undid, run: drafting fails, and nothing after it ever runs."""
    run, reached = released(gate_copy, tmp_path, answer("0.4.0"), CHAINED_BEHIND_DRAFTING)

    equal(
        results(run),
        {
            DRAFTING: Result.FAILURE,
            PUBLISHING: Result.SKIPPED,
            ARTIFACTS: Result.SKIPPED,
            PUBLISH: Result.SKIPPED,
            REPORTING: Result.SUCCESS,
        },
        describing="what the forge would report each job as",
    )
    equal(reached, [], describing="the downstream recipes reached")


@pytest.mark.parametrize(
    ("edits", "expected", "reaches_publish"),
    [
        # The build's gate removed: the build runs on a push that cut nothing,
        # and the publish's own gate is what still holds.
        (
            (ARTIFACTS_UNGATED,),
            {ARTIFACTS: Result.SUCCESS, PUBLISH: Result.SKIPPED},
            False,
        ),
        # The publish's gate removed alone: the build's gate still skips the
        # build, and a skipped dependency skips the publish with it.
        (
            (PUBLISH_UNGATED,),
            {ARTIFACTS: Result.SKIPPED, PUBLISH: Result.SKIPPED},
            False,
        ),
        # Both removed: the publish runs on a push that cut nothing, which is
        # the push the registries refuse and the base branch goes red on.
        (
            (ARTIFACTS_UNGATED, PUBLISH_UNGATED),
            {ARTIFACTS: Result.SUCCESS, PUBLISH: Result.SUCCESS},
            True,
        ),
    ],
)
def test_a_downstream_job_without_its_gate_runs_on_a_push_that_cut_nothing(
    edits: tuple[tuple[str, str], ...],
    expected: dict[str, Result],
    reaches_publish: bool,
    gate_copy: Callable[..., GateCopy],
    tmp_path: Path,
) -> None:
    """Each gate removed in turn, over an empty answer: what then runs is what the gate stopped."""
    run, reached = released(gate_copy, tmp_path, answer(), *edits)

    equal(run.result(PUBLISHING), Result.SUCCESS, describing="the publishing job's result")
    equal(
        {job: str(run.result(job)) for job in expected},
        {job: str(result) for job, result in expected.items()},
        describing="what the two downstream jobs do without the gate",
    )
    if reaches_publish:
        contains(reached, "publish-artifacts", describing=f"the recipes reached: {reached}")
    else:
        absent(reached, "publish-artifacts", describing=f"the recipes reached: {reached}")


def test_a_dispatch_naming_an_existing_tag_builds_its_tree_and_publishes_its_version(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """The second shape, run: verified at `release`, built from the tag, published as the tag.

    The release program is never invoked; the build checks out the tag; the
    publisher at the dispatched ref is handed the tag's version; and the
    record the install-path proof reads is in the store, under the name both
    workflows are held to.
    """
    done, version = dispatched(gate_copy, tmp_path, run_id="21")
    tag = f"v{version}"

    equal(
        results(done.run),
        {
            DRAFTING: Result.SKIPPED,
            PUBLISHING: Result.SUCCESS,
            ARTIFACTS: Result.SUCCESS,
            PUBLISH: Result.SUCCESS,
            REPORTING: Result.SUCCESS,
        },
        describing="what the forge would report each job as",
    )
    equal(
        done.run.jobs[PUBLISHING].outputs,
        {RELEASED_FIELD: tag},
        describing="what `release` answered the run publishes",
    )
    equal(done.invoked, [], describing="the release program's invocations on a dispatch")
    equal(
        done.run.jobs[PUBLISHING].boundary(CHECKOUT).given.get("fetch-depth"),
        "0",
        describing="the verifying job's checkout: the whole history and its tags",
    )
    equal(
        done.run.jobs[ARTIFACTS].boundary(CHECKOUT).given.get("ref"),
        tag,
        describing="the tree the build checks out",
    )
    equal(
        done.run.jobs[PUBLISH].boundary(CHECKOUT).given.get("ref"),
        None,
        describing="the publisher's checkout: the dispatched ref, with no `ref` given",
    )
    truth(done.reached.count("build-artifacts") >= 1, describing=f"the builds: {done.reached}")
    equal(
        [entry.publish_version for entry in done.handed("publish-artifacts")],
        [tag],
        describing=f"the {PRINTOBSERVER_PUBLISH_VERSION} the one publish was handed",
    )
    equal(done.store.names(done.run_id), [RECORD_ARTIFACT], describing="what the run uploaded")
    equal(
        done.store.read(done.run_id, RECORD_ARTIFACT, "version"),
        f"{VERSION_FIELD}={version}\n",
        describing="the record the install-path proof reads",
    )


def test_a_dispatch_naming_a_tag_the_checkout_does_not_carry_is_refused_at_release(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """Nothing is built or published for a tag nothing tagged, and no record is uploaded."""
    done, _ = dispatched(gate_copy, tmp_path, "v0.0.1", run_id="22")

    equal(
        results(done.run),
        {
            DRAFTING: Result.SKIPPED,
            PUBLISHING: Result.FAILURE,
            ARTIFACTS: Result.SKIPPED,
            PUBLISH: Result.SKIPPED,
            REPORTING: Result.SUCCESS,
        },
        describing="what the forge would report each job as",
    )
    refused = done.run.jobs[PUBLISHING].steps[-1].output
    contains(refused, "v0.0.1", describing=f"the tag named: {refused}")
    contains(refused, "existing release tag", describing="what a dispatch names")
    equal(done.reached, [], describing="the downstream recipes reached")
    equal(done.invoked, [], describing="the release program's invocations")
    equal(done.store.names(done.run_id), [], describing="what the run uploaded")


def test_a_dispatch_naming_a_tag_over_another_releases_tree_is_refused_at_release(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """A tag that exists over a tree declaring another version names both and stops there."""
    done, version = dispatched(gate_copy, tmp_path, f"v{MISMATCHED}", run_id="23")

    equal(done.run.result(PUBLISHING), Result.FAILURE, describing="the verifying job's result")
    refused = done.run.jobs[PUBLISHING].steps[-1].output
    contains(refused, MISMATCHED, describing=f"the version the tag names: {refused}")
    contains(refused, version, describing="the version the tree declares")
    equal(done.run.result(ARTIFACTS), Result.SKIPPED, describing="the build's result")
    equal(done.run.result(PUBLISH), Result.SKIPPED, describing="the publish's result")
    equal(done.reached, [], describing="the downstream recipes reached")
    equal(done.store.names(done.run_id), [], describing="what the run uploaded")


def test_a_dispatch_on_any_ref_but_main_is_refused_at_release(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """An existing tag dispatched from a branch would publish with whatever that branch carries."""
    done, _ = dispatched(gate_copy, tmp_path, run_id="30", ref="refs/heads/a-branch")

    equal(
        results(done.run),
        {
            DRAFTING: Result.SKIPPED,
            PUBLISHING: Result.FAILURE,
            ARTIFACTS: Result.SKIPPED,
            PUBLISH: Result.SKIPPED,
            REPORTING: Result.SKIPPED,
        },
        describing="what the forge would report each job as",
    )
    refused = done.run.jobs[PUBLISHING].steps[-1].output
    contains(refused, "`refs/heads/a-branch`", describing=f"the ref the run was on: {refused}")
    contains(refused, "`refs/heads/main`", describing="the ref a dispatch is made on")
    equal(done.reached, [], describing="the downstream recipes reached")
    equal(done.invoked, [], describing="the release program's invocations")
    equal(done.store.names(done.run_id), [], describing="what the run uploaded")


def test_the_proof_after_a_dispatched_run_proves_the_version_that_run_recorded(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """The seam between the two workflows: the record uploaded is the version proven."""
    done, version = dispatched(gate_copy, tmp_path, run_id="24")

    proof = proof_after(done, tmp_path, event="workflow_dispatch", run_id="25")

    equal(proof.run.result(RESOLVE), Result.SUCCESS, describing="the resolving job")
    equal(
        proof.run.jobs[RESOLVE].outputs,
        {VERSION_FIELD: version},
        describing="the version `resolve` answered off the record",
    )
    equal(
        proof.run.jobs[RESOLVE].boundary(DOWNLOAD).given.get("name"),
        RECORD_ARTIFACT,
        describing="the artifact `resolve` downloaded",
    )
    equal(
        proof.run.jobs[RESOLVE].boundary(DOWNLOAD).given.get("run-id"),
        done.run_id,
        describing="the run `resolve` downloaded it from",
    )
    absent(
        proof.run.commands(RESOLVE),
        'just release-version "$COMMIT" . >> "$GITHUB_OUTPUT"',
        describing="the push-shaped resolution, which a dispatched run does not take",
    )
    for job in PROVING:
        equal(proof.run.result(job), Result.SUCCESS, describing=f"the `{job}` job")
        equal(
            [entry.proof_version for entry in proof.handed(job)],
            [version] * cells(job),
            describing=f"the {PRINTOBSERVER_PROOF_VERSION} each cell of `{job}` proves",
        )


def test_the_proof_after_a_push_shaped_run_reads_the_version_off_the_tag_as_before(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """After a push-triggered run at a tagged commit, `resolve` answers off the tag."""
    copy = gate_copy()
    version = tagged(copy, mismatched=False)
    done = driven(copy, tmp_path, WORKFLOW, answered=answer(version), run_id="26")

    proof = proof_after(done, tmp_path, event="push", run_id="27", head_sha=head(copy))

    equal(proof.run.result(RESOLVE), Result.SUCCESS, describing="the resolving job")
    equal(
        proof.run.jobs[RESOLVE].outputs,
        {VERSION_FIELD: version},
        describing="the version `resolve` read off the tag",
    )
    truth(
        not any(b.uses.startswith(DOWNLOAD) for b in proof.run.jobs[RESOLVE].boundaries),
        describing="no record downloaded after a push",
    )
    for job in PROVING:
        equal(
            [entry.proof_version for entry in proof.handed(job)],
            [version] * cells(job),
            describing=f"the {PRINTOBSERVER_PROOF_VERSION} each cell of `{job}` proves",
        )


def test_the_proof_after_a_refused_dispatch_fails_naming_the_missing_record(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """A dispatch refused at `release` leaves no record: one red run beside the red dispatch."""
    done, _ = dispatched(gate_copy, tmp_path, "v0.0.1", run_id="28")

    proof = proof_after(done, tmp_path, event="workflow_dispatch", run_id="29")

    equal(proof.run.result(RESOLVE), Result.FAILURE, describing="the resolving job")
    failed = proof.run.jobs[RESOLVE].steps[-1]
    contains(failed.output, RECORD_ARTIFACT, describing=f"the missing artifact named: {failed}")
    equal(proof.run.jobs[RESOLVE].outputs, {}, describing="no version for the proofs to take")
    for job in PROVING:
        equal(proof.run.result(job), Result.SKIPPED, describing=f"the `{job}` job")
    equal(proof.reached, [], describing="the route proofs reached")


#: The pull request the committed sample of the drafting answer names.
DRAFTED = json.loads((REPO_ROOT / DRAFTED_SAMPLE).read_text(encoding="utf-8"))["prs"][0]

#: What the forge's CLI says refusing to arm auto-merge where the repository
#: does not allow it.
REFUSED = (
    "GraphQL: Pull request Auto merge is not allowed for this repository "
    "(enablePullRequestAutoMerge)"
)


def drafting(copy: GateCopy, tmp_path: Path, drafted: str, refusal: str = "") -> Driven:
    """Run the release workflow's drafting job alone, on a push, over `copy`."""
    # llmlint: ignore[tests_mirror_real_usage] suppressions.toml has the reason.
    return driven(copy, tmp_path, WORKFLOW, only={DRAFTING}, drafted=drafted, refusal=refusal)


def test_the_drafting_job_arms_the_release_pull_request_it_drafted_and_no_other(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """The one pull request the drafting answer names is armed, under the drafting token."""
    copy = gate_copy()

    # llmlint: ignore[tests_mirror_real_usage, e2e_not_mocked] suppressions.toml has the reason.
    done = drafting(copy, tmp_path, (REPO_ROOT / DRAFTED_SAMPLE).read_text(encoding="utf-8"))

    equal(done.run.result(DRAFTING), Result.SUCCESS, describing="the drafting job")
    contains(
        done.invoked,
        "release-pr --backend github --output json",
        describing="how the drafting step asked the release program",
    )
    equal(
        done.armed,
        [
            Armed(
                [*ARM[1:], SQUASH_BODY, DRAFTED["html_url"]],
                "<secret RELEASE_PLZ_TOKEN>",
            )
        ],
        describing="every call the job made to the forge's CLI",
    )
    contains(
        done.run.jobs[DRAFTING].steps[-1].output,
        f"armed #{DRAFTED['number']}",
        describing="what the arming step said",
    )


def test_a_drafting_job_the_forge_refuses_to_arm_fails_naming_the_pull_request(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """A refusal fails the job loudly rather than leaving the release blocked in silence."""
    copy = gate_copy()

    # llmlint: ignore[tests_mirror_real_usage, e2e_not_mocked] suppressions.toml has the reason.
    done = drafting(
        copy, tmp_path, (REPO_ROOT / DRAFTED_SAMPLE).read_text(encoding="utf-8"), REFUSED
    )

    equal(done.run.result(DRAFTING), Result.FAILURE, describing="the drafting job")
    said = done.run.jobs[DRAFTING].steps[-1].output
    contains(said, DRAFTED["html_url"], describing="what the failed arming step said")
    contains(said, REFUSED, describing="what the failed arming step said")
    equal(len(done.armed), 1, describing="the calls the job made to the forge's CLI")


def test_a_drafting_job_that_drafted_nothing_arms_nothing(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """With no release pull request to arm, nothing is asked of the forge and the job passes."""
    copy = gate_copy()

    # llmlint: ignore[tests_mirror_real_usage, e2e_not_mocked] suppressions.toml has the reason.
    done = drafting(copy, tmp_path, '{"prs":[]}')

    equal(done.run.result(DRAFTING), Result.SUCCESS, describing="the drafting job")
    equal(done.armed, [], describing="the calls the job made to the forge's CLI")


def run_url(run_id: str) -> str:
    """The address the forge gives run `run_id` of this repository's workflow."""
    return f"{SERVER}/{REPOSITORY}/actions/runs/{run_id}"


def pushed(
    copy: GateCopy,
    tmp_path: Path,
    tracker: IssuesForge,
    run_id: str,
    *,
    drafted: str = "",
) -> Driven:
    """One push-triggered run of the release workflow, reporting to `tracker`.

    Drafting fails as the wedged one did where `drafted` is empty, and succeeds
    answering it otherwise; publishing cuts nothing either way.
    """
    # llmlint: ignore[tests_mirror_real_usage, e2e_not_mocked] suppressions.toml has the reason.
    return driven(
        copy,
        tmp_path,
        WORKFLOW,
        answered=answer(),
        run_id=run_id,
        drafted=drafted,
        tracker=tracker,
    )


#: What a drafting run that drafted nothing answers.
DRAFTED_NOTHING = '{"prs":[]}'


# llmlint: ignore[expensive_tests_stay_behind_their_own_edge] suppressions.toml has the reason.
def test_a_failing_push_opens_the_issue_a_second_comments_and_a_success_closes_it(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """Three pushes over one forge: the issue is opened, kept, and closed, each naming its run."""
    copy = gate_copy()

    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    with IssuesForge(REPOSITORY, RUN_TOKEN) as tracker:
        first = pushed(copy, tmp_path, tracker, "41")

        equal(
            results(first.run),
            {
                DRAFTING: Result.FAILURE,
                PUBLISHING: Result.SUCCESS,
                ARTIFACTS: Result.SKIPPED,
                PUBLISH: Result.SKIPPED,
                REPORTING: Result.SUCCESS,
            },
            describing="what the forge would report each job of the first run as",
        )
        opened = tracker.open_labelled(LABEL)
        equal(len(opened), 1, describing="the open `release-broken` issues after a first failure")
        contains(opened[0].body, run_url("41"), describing="the run the issue names")
        contains(opened[0].body, f"`{DRAFTING}`", describing="the job the issue names as failed")
        contains(
            first.run.jobs[REPORTING].steps[-1].output,
            f"opened #{opened[0].number}",
            describing="what the reporting step said",
        )

        second = pushed(copy, tmp_path, tracker, "42")

        equal(second.run.result(REPORTING), Result.SUCCESS, describing="the second report")
        equal(
            [issue.number for issue in tracker.open_labelled(LABEL)],
            [opened[0].number],
            describing="the open `release-broken` issues after a second failure",
        )
        comments = tracker.issues[opened[0].number].comments
        equal(len(comments), 1, describing="the comments the second failure left")
        contains(comments[0], run_url("42"), describing="the run the comment names")

        third = pushed(copy, tmp_path, tracker, "43", drafted=DRAFTED_NOTHING)

        equal(
            results(third.run),
            {
                DRAFTING: Result.SUCCESS,
                PUBLISHING: Result.SUCCESS,
                ARTIFACTS: Result.SKIPPED,
                PUBLISH: Result.SKIPPED,
                REPORTING: Result.SUCCESS,
            },
            describing="what the forge would report each job of the succeeding run as",
        )
        equal(tracker.open_labelled(LABEL), [], describing="the open issues after a success")
        closed = tracker.issues[opened[0].number]
        equal(closed.state, "closed", describing="the issue's state after a success")
        contains(closed.comments[-1], run_url("43"), describing="the run the closing names")
        equal(len(tracker.issues), 1, describing="the issues the three runs opened between them")
        truth(
            all(asked.token == RUN_TOKEN for asked in tracker.asked),
            describing=f"every request to carry the run's own token: {tracker.asked}",
        )


# llmlint: ignore[expensive_tests_stay_behind_their_own_edge] suppressions.toml has the reason.
def test_a_succeeding_push_with_nothing_open_writes_nothing(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """The ordinary push: the reporting job reads, finds nothing open, and changes nothing."""
    copy = gate_copy()

    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    with IssuesForge(REPOSITORY, RUN_TOKEN) as tracker:
        done = pushed(copy, tmp_path, tracker, "51", drafted=DRAFTED_NOTHING)

    equal(done.run.result(REPORTING), Result.SUCCESS, describing="the reporting job")
    equal(
        [asked.method for asked in tracker.asked],
        ["GET"],
        describing="what the reporting job asked of the forge",
    )
    equal(tracker.issues, {}, describing="the issues opened")


# llmlint: ignore[expensive_tests_stay_behind_their_own_edge] suppressions.toml has the reason.
def test_a_reporting_job_without_always_is_skipped_on_the_run_it_exists_for(
    gate_copy: Callable[..., GateCopy], tmp_path: Path
) -> None:
    """The defect `release-tracking` refuses, run: drafting fails, and nothing says so."""
    copy = gate_copy()
    copy.edit(WORKFLOW, *REPORTING_WITHOUT_ALWAYS)

    # llmlint: ignore[e2e_not_mocked] suppressions.toml has the reason.
    with IssuesForge(REPOSITORY, RUN_TOKEN) as tracker:
        done = pushed(copy, tmp_path, tracker, "61")

    equal(done.run.result(DRAFTING), Result.FAILURE, describing="the drafting job")
    equal(done.run.result(REPORTING), Result.SKIPPED, describing="the reporting job")
    equal(tracker.asked, [], describing="what was asked of the forge")
