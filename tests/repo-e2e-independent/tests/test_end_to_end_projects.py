"""Every end-to-end test file is collected by exactly the one project it is assigned to.

The end-to-end tier's journeys over a copy of this tree are several Nx projects,
which share `journey`'s helpers; a journey over a fixture of its own, such as
`release-drafting`, is a project of its own and outside this record.

`repo-e2e` holds those helpers and the journeys over them, and each of the
projects beside it holds the journeys over one area — the gate, its tier
selection, the clients, the printer recipes, the install scripts, the installed
service, the release's artifacts and registries, and the server — with edges to
what that area's journeys drive, so the affected tier selects them by what a
change touches. Those run in every `test` job, and together as one session
(`repo_checks.e2e_session`). `repo-e2e-independent` holds the journeys that drive
only this repository's own tooling, workflows and records, and carries the tag
`repo-policy.toml`'s `[gate] platform_independent_tag` declares, so CI may run it
once. `ASSIGNED` is the one record of which file is whose.

Each project's real `test-e2e` target is run here in pytest's collection mode,
through Nx as the gate runs it, and what each collected is held to that record:
a file on disk under any of the tier's directories that no project collects,
one two projects collect, or one another project collects is refused naming it,
and so is a project carrying the tier's target that the record leaves out.
"""

from __future__ import annotations

import json
import re
from pathlib import Path

from journey import REPO_ROOT, capture, clean_environment, output
from repo_checks import e2e_session, gate_tier
from repo_checks.checks_graph import platform_independent_tag, projects
from repo_checks.expect import equal, truth
from repo_checks.model import Repo

#: The project whose journeys are the platform-independent ones.
INDEPENDENT = "repo-e2e-independent"

#: The projects carrying the tier's target that are not journeys over a copy of
#: this tree, and so are outside this record.
OWN_FIXTURE = frozenset({"release-drafting"})

#: Which project collects each of the tier's test files.
ASSIGNED = {
    "repo-e2e": frozenset(
        {
            "test_gate_copy_journey.py",
            "test_host_service_lock.py",
            "test_isolation_copies.py",
            "test_listen_port.py",
            "test_workers.py",
        }
    ),
    "repo-e2e-gate": frozenset(
        {
            "test_bootstrap_journey.py",
            "test_cargo_build_contract_journey.py",
            "test_commit_msg_journey.py",
            "test_fresh_clone_journey.py",
            "test_host_portability_journey.py",
            "test_windows_lint_journey.py",
        }
    ),
    "repo-e2e-tier": frozenset({"test_gate_tier_journey.py"}),
    "repo-e2e-sdk": frozenset({"test_sdk_project_targets.py"}),
    "repo-e2e-printer": frozenset({"test_octoprint_tier.py", "test_printer_smoke_journey.py"}),
    "repo-e2e-install": frozenset(
        {
            "test_install_powershell_script_journey.py",
            "test_install_script_journey.py",
            "test_release_probe_journey.py",
            "test_service_installer_journey.py",
            "test_service_report_journey.py",
        }
    ),
    "repo-e2e-service": frozenset(
        {
            "test_per_user_unix_install_journey.py",
            "test_per_user_windows_install_journey.py",
            "test_prove_service_journey.py",
            "test_service_manager_journey.py",
            "test_windows_service_installer_journey.py",
            "test_world_journey.py",
        }
    ),
    "repo-e2e-release": frozenset(
        {"test_registry_proof_journey.py", "test_shipped_artifacts_journey.py"}
    ),
    "repo-e2e-server": frozenset({"test_server_shutdown_journey.py"}),
    INDEPENDENT: frozenset(
        {
            "test_actions_runner.py",
            "test_bounded_drafting.py",
            "test_end_to_end_projects.py",
            "test_llmlint_harness_journey.py",
            "test_platform_dispatch_journey.py",
            "test_platform_matrix_journey.py",
            "test_release_gating_journey.py",
            "test_release_path_journey.py",
            "test_release_program.py",
            "test_release_tag_journey.py",
            "test_release_workflow_journey.py",
            "test_required_checks_journey.py",
            "test_workflow_validation.py",
        }
    ),
}

#: The projects, by name, and the directory each collects its tests from.
DIRECTORIES = {project: REPO_ROOT / "tests" / project / "tests" for project in ASSIGNED}

#: One collected test as pytest lists it: its file's path from the root, then
#: `::`. Anchored at the tier's own directories, because Nx's stream prefixes
#: each line with the project's name and can split a long one.
COLLECTED = re.compile(r"(?P<path>tests/repo-e2e(?:-[a-z]+)?/tests/[\w/]*test_\w+\.py)::")


def collected_by(project: str) -> set[str]:
    """The test files `project`'s real `test-e2e` target collects, by their path from the root.

    Nx runs the target as the gate does, minus the build it depends on, which
    collection does not need; `PYTEST_ADDOPTS` puts every pytest invocation the
    target's command makes into collection mode.
    """
    environment = clean_environment(PYTEST_ADDOPTS="--collect-only")
    environment.pop(gate_tier.PROJECTS_VARIABLE, None)
    result = capture(
        [
            "bunx",
            "nx",
            "run",
            f"{project}:test-e2e",
            "--excludeTaskDependencies",
            "--skipNxCache",
            "--output-style=stream",
        ],
        REPO_ROOT,
        timeout=600,
        env=environment,
    )
    equal(result.returncode, 0, describing=f"`{project}:test-e2e` collecting:\n{output(result)}")
    return {match["path"] for match in COLLECTED.finditer(result.stdout)}


def on_disk(directory: Path) -> set[str]:
    """Every test file under `directory`, by its path from the root."""
    return {path.relative_to(REPO_ROOT).as_posix() for path in directory.rglob("test_*.py")}


def test_each_project_collects_exactly_the_files_assigned_to_it() -> None:
    """No file is left to no project, run by two, or run by one it is not assigned to."""
    collected = {project: collected_by(project) for project in DIRECTORIES}
    every_file = set().union(
        *(on_disk(directory) for directory in DIRECTORIES.values()),
        *(on_disk(directory) for directory in (REPO_ROOT / "tests").glob("repo-e2e*/tests")),
    )

    equal(
        sorted(every_file - set().union(*collected.values())),
        [],
        describing="test files no project collects",
    )
    names = sorted(collected)
    for index, one in enumerate(names):
        for other in names[index + 1 :]:
            equal(
                sorted(collected[one] & collected[other]),
                [],
                describing=f"test files both `{one}` and `{other}` collect",
            )
    for project, directory in DIRECTORIES.items():
        expected = {
            (directory / name).relative_to(REPO_ROOT).as_posix() for name in ASSIGNED[project]
        }
        equal(sorted(collected[project]), sorted(expected), describing=f"what `{project}` collects")


def test_every_project_carrying_the_tiers_target_is_in_the_record() -> None:
    """A journey project the record leaves out would be one whose files nothing here holds."""
    carrying = {
        project.name
        for project in projects(Repo(REPO_ROOT))
        if e2e_session.TARGET in project.targets
    }

    equal(sorted(carrying - OWN_FIXTURE), sorted(ASSIGNED), describing="the tier's projects")


def test_the_journey_projects_run_as_one_session_and_each_alone_the_same_way() -> None:
    """Every journey project is a session member running the one command its session runs.

    `repo_checks.e2e_session` runs the selected members' directories as one
    session with the parallel pass's options, then the `alone` pass; a member
    whose own command ran them otherwise would pass alone and fail together, or
    the reverse.
    """
    members = e2e_session.members(Repo(REPO_ROOT))

    equal(
        sorted(members), sorted(set(ASSIGNED) - {INDEPENDENT}), describing="the session's members"
    )
    for name, member in sorted(members.items()):
        command = json.loads((REPO_ROOT / "tests" / name / "project.json").read_text())["targets"][
            e2e_session.TARGET
        ]["command"]
        tests = DIRECTORIES[name].relative_to(REPO_ROOT).as_posix()
        equal(member.tests, tests, describing=f"`{name}`'s journeys directory")
        truth(
            command
            in {
                e2e_session.SINGLE_PASS.format(tests=tests),
                e2e_session.BOTH_PASSES.format(tests=tests),
            },
            describing=f"`{name}`'s `{e2e_session.TARGET}` command {command!r}",
        )


def test_the_independent_project_carries_the_declared_tag_and_no_other_does() -> None:
    """The tag is the one `repo-policy.toml` spells, on the one project whose tests are once-run."""
    declared = platform_independent_tag(Repo(REPO_ROOT))
    tags = {
        project: json.loads((directory.parent / "project.json").read_text(encoding="utf-8"))["tags"]
        for project, directory in DIRECTORIES.items()
    }
    truth(declared in tags[INDEPENDENT], describing=f"`{declared}` among {INDEPENDENT}'s {tags}")
    for project, carried in sorted(tags.items()):
        if project != INDEPENDENT:
            truth(declared not in carried, describing=f"`{declared}` absent from {project}'s")
