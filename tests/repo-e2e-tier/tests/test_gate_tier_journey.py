"""The gate's tier parameter, driven through the real recipes and the real Nx.

Each journey commits a change to a copy of the committed tree on a branch off
its `main`, as a contributor would, and runs `just format-check` — the cheapest
graph tier, and one every project declares — at the tier under test. What ran is
read off what Nx itself printed: one `nx run <project>:format-check` per project.
"""

from __future__ import annotations

import json
import os
import re
from collections.abc import Callable
from pathlib import Path

import pytest
from journey import QUIET, GateCopy, capture, clean_environment, plain
from repo_checks.expect import contains, equal, failing, passing, truth
from repo_checks.gate_tier import PROJECTS_VARIABLE

RAN = re.compile(r"^> nx run (?P<project>[^:\s]+):format-check", re.MULTILINE)


#: The nested client suite runs whole: a caller's own `PYTEST_ADDOPTS` selection
#: (`-k` over this file, say) would otherwise deselect every test it has and fail
#: the run these journeys read the coverage of.
UNSELECTED = {"PYTEST_ADDOPTS": ""}


def as_a_clone(copy: GateCopy) -> GateCopy:
    """The copy with its linked `node_modules` ignored, as a clone's installed one is.

    `.gitignore` names `node_modules/`, which matches the directory an install
    writes and not the symbolic link a copy is handed in its place: left
    untracked, the link is a change no project owns, and every run would fall
    back to the whole graph for a reason no clone has.
    """
    with (copy.root / ".git" / "info" / "exclude").open("a", encoding="utf-8") as exclude:
        exclude.write("node_modules\n")
    return copy


def report(output: str) -> str:
    """A coverage report's text with its paths spelled the same on every host.

    Both reports name a file the way the host does, so Windows separates its
    directories with a backslash where every other host uses a slash.
    """
    return plain(output).replace("\\", "/")


def over_the_client(output: str) -> None:
    """Fail unless a report over a Python client change rules on that client alone."""
    contains(output, "coverage: over the projects the change since")
    contains(output, "rust lines not measured: this run's tests reached no crate")
    contains(output, "python/printobserver-sdk/src/printobserver_sdk/__init__.py")
    truth("tools/repo-checks/src" not in output, describing=f"a report over the client:\n{output}")


def ran(output: str) -> set[str]:
    """The projects Nx ran `format-check` for, read off what it printed."""
    return {found["project"] for found in RAN.finditer(plain(output))}


def branch_with_a_change(copy: GateCopy, relative: str) -> None:
    """Commit a formatted change to `relative` on a branch off the copy's `main`."""
    copy.git("checkout", "-q", "-b", "change")
    comment = "#" if relative.endswith(".py") else "//"
    copy.write(relative, f"{copy.read(relative)}\n{comment} A change a contributor made.\n")
    copy.git("add", "-A")
    copy.git("commit", "-q", "-m", "feat: a change to one crate")


def gate_eligible(copy: GateCopy) -> set[str]:
    """Every project declaring the target, read off the project definitions."""
    found: set[str] = set()
    for path in copy.root.glob("**/project.json"):
        if "node_modules" in path.parts:
            continue
        data = json.loads(path.read_text(encoding="utf-8"))
        if "format-check" in data.get("targets", {}):
            found.add(data["name"])
    return found


def test_the_default_tier_runs_the_changed_project_and_its_dependents_alone(
    gate_copy: Callable[..., GateCopy],
) -> None:
    """A change to the vision port reaches what is built from it, and stops there."""
    copy = as_a_clone(gate_copy())
    branch_with_a_change(copy, "crates/printobserver-vision-api/src/lib.rs")

    result = copy.just("format-check", environment=QUIET)

    passing(result, describing="`just format-check` over a one-crate change")
    contains(plain(result.stderr), "gate-tier: affected: the projects the change since")
    selected = ran(result.stdout)
    for reached in (
        "printobserver-vision-api",
        "printobserver-core",
        "printobserver-obico",
        "printobserver-server",
        "printobserver",
    ):
        contains(selected, reached, describing="what a change to the vision port runs")
    for unrelated in ("printobserver-octoprint", "printobserver-types", "printobserver-sdk-node"):
        truth(unrelated not in selected, describing=f"{unrelated} left out of {sorted(selected)}")


#: A file in every project the end-to-end tier's journeys drive or import, and
#: one the program is built from, each with the tier's projects a change to it
#: has to run: every one whose journeys it can break, and no other. Written out
#: rather than read off the projects' own edges, so an edge dropped there — or
#: one drawn where nothing needs it — is a failure here.
EXERCISED_BY_THE_E2E_TIER = {
    "printobserver": "crates/printobserver/src/main.rs",
    "printobserver-server": "crates/printobserver-server/src/lib.rs",
    "printobserver-sdk-node": "npm/printobserver-sdk/src/index.ts",
    "printobserver-sdk-python": "python/printobserver-sdk/src/printobserver_sdk/__init__.py",
    "release-artifacts": "tools/release-artifacts/src/release_artifacts/__init__.py",
    "repo-checks": "tools/repo-checks/src/repo_checks/__init__.py",
    "octoprint-env": "tools/octoprint-env/octoprint_env.py",
    "printer-smoke": "tools/printer-smoke/printer_smoke.py",
}

#: The projects that run the real program, the selection journey over every
#: project's edges, and the release journeys drafting over every crate.
RUNS_THE_PROGRAM = frozenset(
    {
        "repo-e2e-independent",
        "repo-e2e-printer",
        "repo-e2e-release",
        "repo-e2e-server",
        "repo-e2e-service",
        "repo-e2e-tier",
    }
)
SELECTED_BY = {
    "crates/printobserver/src/main.rs": RUNS_THE_PROGRAM,
    "crates/printobserver-server/src/lib.rs": RUNS_THE_PROGRAM,
    "npm/printobserver-sdk/src/index.ts": frozenset(
        {"repo-e2e-release", "repo-e2e-sdk", "repo-e2e-tier"}
    ),
    "python/printobserver-sdk/src/printobserver_sdk/__init__.py": frozenset(
        {"repo-e2e-printer", "repo-e2e-release", "repo-e2e-sdk", "repo-e2e-tier"}
    ),
    "tools/release-artifacts/src/release_artifacts/__init__.py": frozenset(
        {
            "repo-e2e-independent",
            "repo-e2e-install",
            "repo-e2e-printer",
            "repo-e2e-release",
            "repo-e2e-service",
            "repo-e2e-tier",
        }
    ),
    "tools/repo-checks/src/repo_checks/__init__.py": frozenset(
        {
            "release-drafting",
            "repo-e2e",
            "repo-e2e-gate",
            "repo-e2e-independent",
            "repo-e2e-install",
            "repo-e2e-printer",
            "repo-e2e-release",
            "repo-e2e-sdk",
            "repo-e2e-server",
            "repo-e2e-service",
            "repo-e2e-tier",
        }
    ),
    "tools/octoprint-env/octoprint_env.py": frozenset({"repo-e2e-printer", "repo-e2e-tier"}),
    "tools/printer-smoke/printer_smoke.py": frozenset({"repo-e2e-printer", "repo-e2e-tier"}),
}

#: The line Nx prints as it runs one project's task of the tier's target, which
#: is what selection means: read off Nx itself, as `RAN` reads `format-check`,
#: rather than off what the target printed, which Nx does not always pass on for
#: a command that finishes at once.
SELECTED = re.compile(r"> nx run (?P<project>[^:\s]+):test-e2e")


def selected(output: str) -> set[str]:
    """The projects whose `test-e2e` task one run of the tier ran."""
    return {match["project"] for match in SELECTED.finditer(plain(output))}


@pytest.fixture(scope="module")
def stood_in_clone(tmp_path_factory: pytest.TempPathFactory, shared_venv: Path) -> GateCopy:
    """One clone, with the end-to-end suites stood in, that each selection case branches.

    The cases differ only in the branch they commit, so they share the clone a
    contributor would have, each starting its branch afresh from `main` — and
    each run after the first reads the project graph Nx kept in it, as a run in
    that contributor's clone does, rather than paying for a copy and a cold
    graph of its own.
    """
    copy = as_a_clone(GateCopy(tmp_path_factory.mktemp("selection") / "copy", shared_venv))
    standing_in_for_the_suite(copy)
    return copy


def afresh_from_main(copy: GateCopy, relative: str) -> None:
    """Commit a change to `relative` on a `change` branch started again from `main`."""
    copy.git("checkout", "-q", "main")
    if copy.git("branch", "--list", "change"):
        copy.git("branch", "-q", "-D", "change")
    branch_with_a_change(copy, relative)


@pytest.mark.parametrize("changed", sorted(EXERCISED_BY_THE_E2E_TIER.values()))
def test_a_change_to_what_the_end_to_end_tier_exercises_selects_it(
    stood_in_clone: GateCopy, changed: str
) -> None:
    """`just test-e2e` at the affected tier runs the tier for a change it can be broken by."""
    copy = stood_in_clone
    afresh_from_main(copy, changed)

    result = copy.just("test-e2e", environment=QUIET)

    passing(result, describing=f"`just test-e2e` over a change to {changed}")
    contains(plain(result.stderr), "gate-tier: affected: the projects the change since")
    equal(
        selected(result.stdout),
        set(SELECTED_BY[changed]),
        describing=f"what a change to {changed} runs",
    )


def test_a_change_to_what_the_end_to_end_tier_never_reaches_leaves_it_out(
    stood_in_clone: GateCopy,
) -> None:
    """The scheduled Obico tier's environment is no journey's, so a change there runs none."""
    copy = stood_in_clone
    afresh_from_main(copy, "tools/obico-env/obico_env.py")

    result = copy.just("test-e2e", environment=QUIET)

    passing(result, describing="`just test-e2e` over a change to the Obico environment")
    contains(plain(result.stderr), "gate-tier: affected: the projects the change since")
    equal(selected(result.stdout), set(), describing=f"the tier left out of:\n{result.stdout}")


#: The projects carrying the end-to-end tier's target, by their directory.
END_TO_END_PROJECTS = (
    "tests/repo-e2e",
    "tests/repo-e2e-gate",
    "tests/repo-e2e-independent",
    "tests/repo-e2e-install",
    "tests/repo-e2e-printer",
    "tests/repo-e2e-release",
    "tests/repo-e2e-sdk",
    "tests/repo-e2e-server",
    "tests/repo-e2e-service",
    "tests/repo-e2e-tier",
    "tests/release-drafting",
)


def standing_in_for_the_suite(copy: GateCopy) -> None:
    """Commit, on the copy's `main`, `test-e2e` targets that do nothing.

    The project graph's edges, and so which projects a change selects, are the
    copy's own and unchanged. Only what selection would then run is replaced,
    in each of the tier's projects: the suite, and any build it waits on,
    which is a task-graph edge and selects nothing.
    """
    for directory in END_TO_END_PROJECTS:
        project = copy.root / directory / "project.json"
        declared = json.loads(project.read_text(encoding="utf-8"))
        declared["targets"]["test-e2e"]["command"] = "echo the suite runs as this journey"
        declared["targets"]["test-e2e"].pop("dependsOn", None)
        project.write_text(json.dumps(declared, indent=2) + "\n", encoding="utf-8")
    copy.git("commit", "-q", "-am", "test: stand in for the end-to-end suites")


def test_the_sweep_runs_every_gate_eligible_project(gate_copy: Callable[..., GateCopy]) -> None:
    """`all` is the whole graph whatever the change, and whatever base the environment names."""
    copy = as_a_clone(gate_copy())
    branch_with_a_change(copy, "crates/printobserver-vision-api/src/lib.rs")

    result = copy.just("format-check", "all", environment={**QUIET, "NX_BASE": "$(id)"})

    passing(result, describing="`just format-check all`")
    equal(ran(result.stdout), gate_eligible(copy), describing="what the sweep runs")


def test_a_base_that_is_not_a_ref_or_a_sha_is_refused_before_anything_runs(
    gate_copy: Callable[..., GateCopy],
) -> None:
    """The environment is a boundary: a base carrying shell syntax never reaches git or nx."""
    copy = as_a_clone(gate_copy())

    result = copy.just("format-check", environment={**QUIET, "NX_BASE": "main;touch pwned"})

    failing(result, naming="is neither a plain ref name nor a commit SHA")
    equal(ran(result.stdout), set(), describing="what ran after the refusal")
    truth(not (copy.root / "pwned").exists(), describing="the base's payload never executing")


def test_with_no_base_to_derive_the_whole_graph_runs(gate_copy: Callable[..., GateCopy]) -> None:
    """A history with no `main` to fork from has no change to scope by: it fails closed."""
    copy = as_a_clone(gate_copy())
    copy.git("branch", "-q", "-m", "main", "elsewhere")

    result = copy.just("format-check", environment=QUIET)

    passing(result, describing="`just format-check` with nothing to fork from")
    contains(plain(result.stderr), "no merge base of HEAD with origin/main or main")
    equal(ran(result.stdout), gate_eligible(copy), describing="what a base-less run runs")


def test_a_change_no_project_owns_runs_the_whole_graph(gate_copy: Callable[..., GateCopy]) -> None:
    """The justfile is read by suites the graph cannot name, so every project runs."""
    copy = as_a_clone(gate_copy())
    copy.git("checkout", "-q", "-b", "change")
    copy.write("justfile", copy.read("justfile") + "\n# A change to the command surface.\n")
    copy.git("commit", "-q", "-am", "chore: a change no project owns")

    result = copy.just("format-check", environment=QUIET)

    passing(result, describing="`just format-check` over a justfile change")
    contains(plain(result.stderr), "touches justfile, which no project owns")
    equal(ran(result.stdout), gate_eligible(copy), describing="what a root-file change runs")


def test_the_affected_coverage_report_rules_on_no_code_its_run_did_not_measure(
    gate_copy: Callable[..., GateCopy],
) -> None:
    """A change whose projects carry no measured tests leaves both floors unruled, not failed."""
    copy = as_a_clone(gate_copy())
    branch_with_a_change(copy, "tools/obico-env/obico_env.py")

    result = copy.just("coverage", environment=QUIET)

    passing(result, describing="`just coverage` over a change no measured suite covers")
    contains(
        plain(result.stdout),
        "coverage: rust lines not measured: this run's tests reached no crate (floor 95%), "
        "python lines not measured: this run's tests reached no Python source (floor 95%)",
    )


def test_the_affected_coverage_report_is_over_the_code_its_run_measured(
    gate_copy: Callable[..., GateCopy],
) -> None:
    """A change to the Python client measures that client, and the report rules on it alone.

    The client's own `test` target is run, through Nx as the test tier runs it,
    rather than the whole affected tier: the change reaches `printer-smoke` too,
    whose suite measures no coverage and so gives the report nothing to read,
    and the tier's selection is what the `format-check` journeys above prove.
    """
    copy = as_a_clone(gate_copy())
    branch_with_a_change(copy, "python/printobserver-sdk/src/printobserver_sdk/__init__.py")

    tested = capture(
        [
            "bunx",
            "nx",
            "run-many",
            "-t",
            "test",
            "--projects=printobserver-sdk-python",
            "--output-style=stream",
        ],
        copy.root,
        timeout=1800,
        env=clean_environment(UV_PROJECT_ENVIRONMENT=str(copy.shared_venv), **QUIET, **UNSELECTED),
    )
    passing(tested, describing="the Python client's own `test` target")
    reported = copy.just("coverage", environment=QUIET)

    passing(reported, describing="`just coverage` over the client's own run")
    over_the_client(report(reported.stdout))


def test_a_windows_report_is_read_over_the_client_as_any_other_is() -> None:
    """The report `gate (windows-aarch64)` printed, separators and all, rules on the client.

    Its paths are the ones coverage.py wrote on that runner; read unnormalised,
    the client's file is never found and the tool packages' never could be.
    """
    windows = (
        "\x1b[1mcoverage: over the projects the change since a4676b396495"
        " (the merge base of HEAD with main) reaches\x1b[0m\n"
        "Name                                                         Stmts   Miss  Cover\n"
        "python\\printobserver-sdk\\src\\printobserver_sdk\\__init__.py       5      0   100%\n"
        "python\\printobserver-sdk\\src\\printobserver_sdk\\_client.py       80      5    94%\n"
        "coverage: rust lines not measured: this run's tests reached no crate (floor 95%),"
        " python lines 97% (floor 95%)\n"
    )

    over_the_client(report(windows))
    with pytest.raises(AssertionError, match="tools/repo-checks/src"):
        over_the_client(
            report(windows + "tools\\repo-checks\\src\\repo_checks\\expect.py  10  0  100%\n")
        )


@pytest.mark.skipif(
    os.environ.get("PRINTOBSERVER_PLATFORM") == "windows-aarch64",
    reason="that toolchain cannot read its own profiles; repo-policy.toml records the exemption",
)
def test_the_affected_rust_report_is_over_every_crate_when_the_change_reaches_one(
    gate_copy: Callable[..., GateCopy], monkeypatch: pytest.MonkeyPatch
) -> None:
    """A one-crate change's Rust floor rules on the workspace's figure, as the sweep's does.

    Two crates' `test` targets are run — the changed one's and one it does not
    reach — so the report has both to read, and `just coverage` has to keep the
    second by the real graph's own answer that the change reaches some crate.
    Every other project measuring a crate is left unrun here because the
    program's own journeys are the costliest suite in the tree, and that the
    test tier runs them is the selection journey's below. So are the Python
    suites the change reaches, which is why the recipe's verdict is not what is
    asserted: with most suites unrun, neither floor is met.
    """
    copy = as_a_clone(gate_copy())
    branch_with_a_change(copy, "crates/printobserver-vision-api/src/lib.rs")
    for name in list(os.environ):
        if name.startswith(("CARGO_LLVM_COV", "LLVM_PROFILE_FILE")) or name == "CARGO_TARGET_DIR":
            monkeypatch.delenv(name)
    environment = clean_environment(UV_PROJECT_ENVIRONMENT=str(copy.shared_venv), **QUIET)

    tested = capture(
        [
            "bunx",
            "nx",
            "run-many",
            "-t",
            "test",
            "--projects=printobserver-vision-api,printobserver-octoprint",
            "--output-style=stream",
        ],
        copy.root,
        timeout=1800,
        env=environment,
    )
    passing(tested, describing="the two crates' own `test` targets")
    reported = copy.just("coverage", environment=QUIET)

    output = report(reported.stdout)
    contains(output, "coverage: over the projects the change since")
    contains(output, "printobserver-vision-api/src/lib.rs", describing="the Rust report")
    truth("rust lines not measured" not in output, describing=f"a Rust total in:\n{output}")
    contains(output, "and every crate, because it reaches one")
    contains(output, "printobserver-octoprint/src/", describing="a crate the change did not reach")


#: Every project whose `test` target measures a crate, written out rather than
#: read off the targets, so one the selection stops recognising is a failure.
MEASURES_A_CRATE = frozenset(
    {
        "printobserver",
        "printobserver-core",
        "printobserver-obico",
        "printobserver-octoprint",
        "printobserver-oneharness",
        "printobserver-panels",
        "printobserver-panels-fixtures",
        "printobserver-printer-api",
        "printobserver-sdk",
        "printobserver-server",
        "printobserver-store-sqlite",
        "printobserver-supervisor-api",
        "printobserver-types",
        "printobserver-vision-api",
    }
)
TESTED = re.compile(r"> nx run (?P<project>[^:\s]+):test(?=\s|$)", re.MULTILINE)


def test_a_change_to_one_crate_tests_every_project_measuring_one(
    gate_copy: Callable[..., GateCopy],
) -> None:
    """`just test` over a change to the server alone measures the whole workspace.

    A change to the Python client reaches no crate and measures none, and the
    timing budgets a crate's directory holds stay with the changes reaching
    them, as `just ci-test` runs them apart. Each `test` and `budgets` target is
    stood in for, naming what it stands in for, so what is proven is the
    selection the real recipe hands the real Nx.
    """
    copy = as_a_clone(gate_copy())
    for project in copy.root.glob("**/project.json"):
        if "node_modules" in project.parts:
            continue
        declared = json.loads(project.read_text(encoding="utf-8"))
        for target in ("test", "budgets"):
            if target in declared.get("targets", {}):
                stood_in = declared["targets"][target]
                measures = "cargo llvm-cov" in stood_in["command"]
                stood_in["command"] = f"echo {'cargo llvm-cov' if measures else target}"
                stood_in.pop("dependsOn", None)
        project.write_text(json.dumps(declared, indent=2) + "\n", encoding="utf-8")
    copy.git("commit", "-q", "-am", "test: stand in for the measured suites")
    on_the_test_jobs_side = {**QUIET, PROJECTS_VARIABLE: "!platform:independent,!type:budget"}

    afresh_from_main(copy, "crates/printobserver-server/src/lib.rs")
    crate = copy.just("test", environment=on_the_test_jobs_side)
    afresh_from_main(copy, "python/printobserver-sdk/src/printobserver_sdk/__init__.py")
    client = copy.just("test", environment=on_the_test_jobs_side)

    passing(crate, describing="`just test` over a change to the server")
    contains(plain(crate.stderr), "the Rust coverage floor is over every crate")
    tested = {match["project"] for match in TESTED.finditer(plain(crate.stdout))}
    equal(MEASURES_A_CRATE - tested, set(), describing="measuring projects the run left out")
    truth(
        not any(name.endswith("-budget") for name in tested),
        describing=f"no timing budget among {sorted(tested)}",
    )
    passing(client, describing="`just test` over a change to the Python client")
    unmeasured = {match["project"] for match in TESTED.finditer(plain(client.stdout))}
    truth(unmeasured, describing="the projects a client change tests")
    equal(unmeasured & MEASURES_A_CRATE, set(), describing="crates a client change measures")


def test_a_named_head_leaves_out_what_landed_after_it(gate_copy: Callable[..., GateCopy]) -> None:
    """`nx-set-shas` names a head; a commit past it is not this run's change."""
    copy = as_a_clone(gate_copy())
    branch_with_a_change(copy, "crates/printobserver-vision-api/src/lib.rs")
    head = copy.git("rev-parse", "HEAD")
    copy.write(
        "crates/printobserver-octoprint/src/lib.rs",
        copy.read("crates/printobserver-octoprint/src/lib.rs") + "\n// A later change.\n",
    )
    copy.git("commit", "-q", "-am", "feat: a later change to another crate")

    result = copy.just("format-check", environment={**QUIET, "NX_HEAD": head})

    passing(result, describing="`just format-check` bounded at a named head")
    selected = ran(result.stdout)
    contains(selected, "printobserver-vision-api", describing="what the bounded range runs")
    truth(
        "printobserver-octoprint" not in selected,
        describing=f"the crate changed after the head left out of {sorted(selected)}",
    )


@pytest.mark.skipif(
    os.environ.get("PRINTOBSERVER_PLATFORM") == "windows-aarch64",
    reason="that toolchain cannot read its own profiles; repo-policy.toml records the exemption",
)
def test_each_side_of_a_split_test_tier_reports_its_own_ecosystem_of_the_change(
    gate_copy: Callable[..., GateCopy], monkeypatch: pytest.MonkeyPatch
) -> None:
    """A change to a crate and to the Python client: each side's report is its own half.

    The changed crate's and the client's own `test` targets are run, so each
    ecosystem has measurements to read, and `just coverage` is run once per side
    of a project tag, as `just ci-lint` and `just ci-test` run it once per side
    of `platform:independent`. The tag here is `lang:rust`, which splits this
    change by ecosystem, so which side reported what can be read off the
    reports. At the affected tier, through the real graph's own answer, the Rust
    side reports the crate and rules on no Python source, and the other side
    reports the client and rules on no crate, so the two sides' floors together
    rule on what one report over every project does.
    """
    copy = as_a_clone(gate_copy())
    branch_with_a_change(copy, "crates/printobserver-vision-api/src/lib.rs")
    client = "python/printobserver-sdk/src/printobserver_sdk/__init__.py"
    copy.write(client, f"{copy.read(client)}\n# A change a contributor made.\n")
    copy.git("add", "-A")
    copy.git("commit", "-q", "-m", "feat: a change to the Python client")
    for name in list(os.environ):
        if name.startswith(("CARGO_LLVM_COV", "LLVM_PROFILE_FILE")) or name == "CARGO_TARGET_DIR":
            monkeypatch.delenv(name)
    tested = capture(
        [
            "bunx",
            "nx",
            "run-many",
            "-t",
            "test",
            "--projects=printobserver-vision-api,printobserver-sdk-python",
            "--output-style=stream",
        ],
        copy.root,
        timeout=1800,
        env=clean_environment(UV_PROJECT_ENVIRONMENT=str(copy.shared_venv), **QUIET, **UNSELECTED),
    )
    passing(tested, describing="the crate's and the client's own `test` targets")

    rust = report(
        copy.just("coverage", environment={**QUIET, PROJECTS_VARIABLE: "lang:rust"}).stdout
    )
    others = report(
        copy.just("coverage", environment={**QUIET, PROJECTS_VARIABLE: "!lang:rust"}).stdout
    )

    contains(rust, "only lang:rust's side")
    contains(rust, "printobserver-vision-api/src/lib.rs", describing="the Rust side's report")
    contains(rust, "python lines not measured: this run's tests reached no Python source")
    truth(
        "printobserver_sdk" not in rust, describing=f"the Rust side leaving the client out:\n{rust}"
    )
    contains(others, "only !lang:rust's side")
    contains(others, client, describing="the other side's report")
    contains(others, "rust lines not measured: this run's tests reached no crate")
    truth(
        "printobserver-vision-api" not in others,
        describing=f"the other side leaving the crate out:\n{others}",
    )


#: Preloaded into every Node process a recipe starts, it makes the Nx host as
#: slow as a loaded Windows runner at the two moments that runner is slow. Nx
#: builds its native `ProcessMetricsCollector` on the host's main thread the
#: first time a plugin worker connects, and the constructor refreshes every
#: process on the machine before it returns; a runner busy compiling made that
#: take longer than the ten seconds each worker waits for its `load` message.
#: The first block starves the host while its workers boot, as that runner did,
#: so it reaches every worker in one tick; the second is the slow refresh.
SLOW_HOST = """
const Module = require("node:module");
const childProcess = require("node:child_process");
const block = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
const spawn = childProcess.spawn;
let starved = false;
childProcess.spawn = function (command, args, ...rest) {
  const child = spawn.call(this, command, args, ...rest);
  if (!starved && Array.isArray(args) && args.some((a) => String(a).endsWith("plugin-worker.js"))) {
    starved = true;
    setImmediate(() => block(3000));
  }
  return child;
};
const load = Module._load;
Module._load = function (request, ...rest) {
  const loaded = load.call(this, request, ...rest);
  if (request === "./native-bindings.js" && !loaded.slowedByTheJourney) {
    const Collector = loaded.ProcessMetricsCollector;
    loaded.ProcessMetricsCollector = function (...args) {
      block(15000);
      return new Collector(...args);
    };
    loaded.slowedByTheJourney = true;
  }
  return loaded;
};
"""

#: What a plugin worker says when it gives up on a host that never sent `load`.
WORKER_GAVE_UP = "did not receive a load message within 10 seconds"


def test_a_graph_tier_survives_a_host_too_slow_for_the_plugin_workers(
    gate_copy: Callable[..., GateCopy],
) -> None:
    """`just format-check` on a host whose Nx stalls past the plugin workers' wait passes."""
    copy = as_a_clone(gate_copy())
    branch_with_a_change(copy, "tools/obico-env/obico_env.py")
    preload = copy.root.parent / f"{copy.root.name}-slow-host.cjs"
    preload.write_text(SLOW_HOST, encoding="utf-8")
    # Nx keeps its plugins in-process for an agent's sandbox whatever the
    # recipes say, so a sandboxed host would pass this without the recipes' part.
    unsandboxed = dict.fromkeys(
        ("SANDBOX_RUNTIME", "GEMINI_SANDBOX", "CODEX_SANDBOX", "CURSOR_SANDBOX"), ""
    )

    result = copy.just(
        "format-check",
        environment={
            **QUIET,
            **unsandboxed,
            "NODE_OPTIONS": f'--require "{preload.as_posix()}"',
        },
    )

    passing(result, describing="`just format-check` with a stalling Nx host")
    truth(
        WORKER_GAVE_UP not in result.stdout + result.stderr,
        describing=f"no plugin worker giving up:\n{result.stdout}{result.stderr}",
    )
    equal(ran(result.stdout), {"obico-env"}, describing="what a change to the Obico tier runs")
