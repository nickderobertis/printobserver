"""The printer integration tier's job, held to the recipe set, the platform list and every change.

Every journey below drives the committed check against a real copy of the
committed tree with one defect in it. Two of them are about the supported-
platform list rather than the job, because that list is a source this
repository's integration job is derived from and not one it may edit to fit:
a list that gained a platform refuses an unchanged job, and a list that lost one
it carried at the base revision is refused outright.

The last two are about the Nx graph rather than the job: there is one printer,
so the tier's target is unparallelisable, and neither the graph's declaration
nor a project taking it back may leave two of its tasks free to drive that one
machine at once.
"""

from __future__ import annotations

from collections.abc import Callable
from pathlib import Path

import pytest
from closures import closure
from repo_checks.checks_integration import integration_tier
from repo_checks.expect import accepted, contains, refused
from repo_checks.fixture_repository import init_repository
from repo_checks.model import Repo
from repo_checks.shell import run
from treecopy import Tree

#: The files the checks this module drives read; see `closures`.
CLOSURE = closure("integration-tier")

CI = ".github/workflows/ci.yml"
#: The pull-request trigger's activity types, as the committed workflow spells them.
TYPES = "    types: [opened, synchronize, reopened]\n"
AARCH64_ENTRY = "          - id: linux-aarch64\n            runner: ubuntu-24.04-arm\n"
RISCV64 = (
    "- `linux-riscv64` — runner `ubuntu-24.04-riscv`, Rust target "
    "`riscv64gc-unknown-linux-gnu`, service manager `systemd`, install path: yes\n"
)
AARCH64_PLATFORM = (
    "- `linux-aarch64` — runner `ubuntu-24.04-arm`, Rust target "
    "`aarch64-unknown-linux-gnu`, service manager `systemd`, "
    "per-user manager `systemd-user`, install path: yes\n"
)
NO_EXCLUSIONS = """[//]: # (BEGIN virtual-printer-exclusions)
No platform is excluded. OctoPrint's virtual printer is a bundled pure-Python
plugin that needs no hardware, so it is available on every platform the list
above names, and the integration job runs on all of them.
[//]: # (END virtual-printer-exclusions)"""


#: The integration job's own key: the `test` job runs the tier in every cell but
#: macOS's, which `test-macos` carries.
TEST_JOB = "\n  test:\n"
#: The one condition the integration job carries, as the committed workflow spells it.
PULL_REQUEST_ONLY = "    if: github.event_name == 'pull_request'\n"


def _integration_matrix_entry(tree: Tree, old: str, new: str) -> None:
    """Edit the integration job, the `test` job, from its own key onwards."""
    text = tree.read(CI)
    start = text.index(TEST_JOB)
    head, tail = text[:start], text[start:]
    if old not in tail:
        message = f"{CI}'s integration job does not contain {old!r}; the fixture is stale"
        raise AssertionError(message)
    tree.write(CI, head + tail.replace(old, new, 1))


def test_the_committed_configuration_is_accepted(committed: Repo) -> None:
    """The job this repository ships runs the tier, everywhere, on every change."""
    accepted(integration_tier(committed))


def test_a_configuration_with_no_integration_job_is_refused(tree: Callable[[], Tree]) -> None:
    """A tier nothing runs proves nothing — and a job with no bring-up is not one."""
    broken = tree()
    broken.edit(CI, "      - run: just octoprint-up\n", "")

    findings = integration_tier(broken.repo)

    refused(findings, "declares no printer-integration job")


def test_a_step_naming_a_recipe_the_set_does_not_declare_is_refused(
    tree: Callable[[], Tree],
) -> None:
    """The job's steps are this repository's recipes, not commands of their own."""
    broken = tree()
    broken.edit(CI, "      - run: just ci-test\n", "      - run: just ci-tests\n")

    findings = integration_tier(broken.repo)

    refused(findings, "`just ci-tests`, which the recipe set does not declare")


def test_a_step_running_something_that_is_not_a_recipe_is_refused(
    tree: Callable[[], Tree],
) -> None:
    """A job that ran the tier its own way would not be running this repository's tier."""
    broken = tree()
    broken.edit(
        CI,
        "      - run: just ci-test\n",
        "      - run: uv run -q pytest tools/octoprint-env/tests\n",
    )

    findings = integration_tier(broken.repo)

    refused(findings, "which is not one of this repository's recipes")


def test_a_job_omitting_the_bring_down_recipe_is_refused(tree: Callable[[], Tree]) -> None:
    """An environment nothing stops is a runner nobody stopped."""
    broken = tree()
    broken.edit(broken_path := CI, "        run: just octoprint-down\n", "")
    broken.edit(broken_path, "      - if: always()\n", "")

    findings = integration_tier(broken.repo)

    refused(findings, "does not run `just octoprint-down`")


def test_a_job_omitting_a_platform_no_exclusion_records_is_refused(
    tree: Callable[[], Tree],
) -> None:
    """The matrix is the list minus the exclusions, and nothing is excluded today."""
    broken = tree()
    _integration_matrix_entry(broken, AARCH64_ENTRY, "")

    findings = integration_tier(broken.repo)

    refused(findings, "omits platform `linux-aarch64`")


def test_a_job_naming_a_platform_the_list_does_not_name_is_refused(
    tree: Callable[[], Tree],
) -> None:
    """The job cannot widen past the list it is derived from either."""
    broken = tree()
    _integration_matrix_entry(
        broken,
        AARCH64_ENTRY,
        AARCH64_ENTRY + "          - id: linux-riscv64\n            runner: ubuntu-24.04-riscv\n",
    )

    findings = integration_tier(broken.repo)

    refused(findings, "`linux-riscv64`, which AGENTS.md's supported-platform list does not")


def test_an_exclusion_with_no_reason_is_refused(tree: Callable[[], Tree]) -> None:
    """A platform excluded with no reason is a narrowing nobody has to justify."""
    broken = tree()
    broken.edit(
        "AGENTS.md",
        NO_EXCLUSIONS,
        "[//]: # (BEGIN virtual-printer-exclusions)\n"
        "- `linux-aarch64`\n"
        "[//]: # (END virtual-printer-exclusions)",
    )

    findings = integration_tier(broken.repo)

    refused(findings, "with no reason it is")


def test_an_exclusion_with_a_reason_admits_a_matrix_without_that_platform(
    tree: Callable[[], Tree],
) -> None:
    """The exclusion mechanism works, so a real one is recorded rather than hidden."""
    allowed = tree()
    allowed.edit(
        "AGENTS.md",
        NO_EXCLUSIONS,
        "[//]: # (BEGIN virtual-printer-exclusions)\n"
        "- `linux-aarch64` — no OctoPrint wheel is published for this architecture in "
        "the pinned release, so the virtual printer cannot be started here.\n"
        "[//]: # (END virtual-printer-exclusions)",
    )
    _integration_matrix_entry(allowed, AARCH64_ENTRY, "")

    accepted(integration_tier(allowed.repo), describing="a job that skips an excluded platform")


def test_a_list_that_gains_a_platform_refuses_the_unchanged_job(
    tree: Callable[[], Tree],
) -> None:
    """The list is the source, not the matrix beside it."""
    broken = tree()
    broken.edit("AGENTS.md", AARCH64_PLATFORM, AARCH64_PLATFORM + RISCV64)

    findings = integration_tier(broken.repo)

    refused(findings, "omits platform `linux-riscv64`")


def _committed(root: Path, message: str) -> str:
    """Commit whatever is in a copy, and answer with the revision it made."""
    for arguments in (
        ["add", "-A"],
        [
            "-c",
            "user.email=test@example.com",
            "-c",
            "user.name=test",
            "commit",
            "-q",
            "-m",
            message,
        ],
    ):
        run(["git", *arguments], cwd=root, check=True)
    return run(["git", "rev-parse", "HEAD"], cwd=root, check=True).stdout.strip()


def test_a_list_that_loses_a_platform_it_carried_at_the_base_is_refused(
    tree: Callable[[], Tree],
) -> None:
    """Deleting a platform and narrowing the job to match is the state this refuses."""
    broken = tree()
    init_repository(broken.root)
    base = _committed(broken.root, "chore: the committed tree, copied")

    broken.edit("AGENTS.md", AARCH64_PLATFORM, "")
    broken.write(CI, broken.read(CI).replace(AARCH64_ENTRY, ""))
    _committed(broken.root, "ci: narrow the platform list and every matrix with it")

    findings = integration_tier(broken.repo, base=base)

    refused(findings, "no longer names `linux-aarch64`")


def test_a_platform_recorded_as_retired_may_leave_the_list(tree: Callable[[], Tree]) -> None:
    """A cut with its reason on record is a decision, and the matrix follows the list."""
    allowed = tree()
    init_repository(allowed.root)
    base = _committed(allowed.root, "chore: the committed tree, copied")

    allowed.edit("AGENTS.md", AARCH64_PLATFORM, "")
    allowed.write(CI, allowed.read(CI).replace(AARCH64_ENTRY, ""))
    allowed.edit(
        "repo-policy.toml",
        "\n[integration]\n",
        '\n[[platforms.retired]]\nid = "linux-aarch64"\n'
        'reason = "the arm runner was withdrawn"\n\n[integration]\n',
    )
    _committed(allowed.root, "chore: retire the arm platform, on record")

    accepted(integration_tier(allowed.repo, base=base), describing="a list narrowed on record")


def test_a_list_that_keeps_every_platform_it_carried_at_the_base_is_accepted(
    tree: Callable[[], Tree],
) -> None:
    """A change that leaves the list alone is not narrowing it."""
    allowed = tree()
    init_repository(allowed.root)
    base = _committed(allowed.root, "chore: the committed tree, copied")

    accepted(integration_tier(allowed.repo, base=base), describing="a list nothing narrowed")


def test_a_workflow_restricted_to_a_branch_pattern_is_refused(tree: Callable[[], Tree]) -> None:
    """A tier that runs on some branches does not run on every change."""
    broken = tree()
    broken.edit(CI, "on:\n  pull_request:\n", "on:\n  pull_request:\n    branches: [main]\n")

    findings = integration_tier(broken.repo)

    refused(findings, "restricted to branches")


def test_a_workflow_restricted_by_changed_path_is_refused(tree: Callable[[], Tree]) -> None:
    """A change that touched no listed path is still a change."""
    broken = tree()
    broken.edit(
        CI,
        "on:\n  pull_request:\n",
        "on:\n  pull_request:\n    paths: ['crates/**']\n",
    )

    findings = integration_tier(broken.repo)

    refused(findings, "restricted by changed path")


def test_a_workflow_firing_on_a_subset_of_the_change_events_is_refused(
    tree: Callable[[], Tree],
) -> None:
    """Both events the base branch receives, or the tier misses some changes."""
    broken = tree()
    broken.edit(
        CI, f"on:\n  pull_request:\n{TYPES}  push:\n    branches: [main]\n", "on:\n  push:\n"
    )

    findings = integration_tier(broken.repo)

    refused(findings, "does not fire on `pull_request`")


def test_a_pull_request_trigger_on_the_default_activity_types_alone_is_accepted(
    tree: Callable[[], Tree],
) -> None:
    """A lift out of draft changes no commit, so the draft's run already answers for it."""
    defaults = tree()
    defaults.edit(CI, TYPES, "")

    accepted(integration_tier(defaults.repo))


def test_a_pull_request_trigger_dropping_a_default_activity_type_is_refused(
    tree: Callable[[], Tree],
) -> None:
    """Naming the activity types replaces GitHub's defaults, so each has to be named."""
    broken = tree()
    broken.edit(CI, TYPES, "    types: [opened, reopened]\n")

    findings = integration_tier(broken.repo)

    refused(findings, "does not run on `synchronize`")


@pytest.mark.parametrize(
    "condition",
    [
        "github.event_name == 'push'",
        "github.event_name == 'pull_request' && github.actor != 'dependabot[bot]'",
    ],
    ids=["another event", "the pull-request condition narrowed further"],
)
def test_a_job_carrying_a_condition_that_skips_it_is_refused(
    tree: Callable[[], Tree], condition: str
) -> None:
    """A condition on the job is a narrowing the triggers do not show.

    Only the pull-request condition itself is admitted, so one that starts from
    it and narrows it further is refused as surely as one naming another event.
    """
    broken = tree()
    _integration_matrix_entry(broken, PULL_REQUEST_ONLY, f"    if: {condition}\n")

    findings = integration_tier(broken.repo)

    refused(findings, f"carries the condition `{condition}`, which skips it for some changes")


def test_the_pull_request_condition_alone_is_admitted(tree: Callable[[], Tree]) -> None:
    """A push to `main` merges a pull request whose own run already ran the tier.

    The committed job carries exactly that condition, and the same job with it
    taken off is accepted too: the condition is admitted, never required.
    """
    committed = tree()
    test_job = committed.read(CI)[committed.read(CI).index(TEST_JOB) :]
    contains(test_job, PULL_REQUEST_ONLY)
    accepted(integration_tier(committed.repo), describing="the pull-request-only job")

    _integration_matrix_entry(committed, PULL_REQUEST_ONLY, "")
    accepted(integration_tier(committed.repo), describing="the job with no condition")


def test_a_macos_cell_with_no_carrier_on_record_is_refused(tree: Callable[[], Tree]) -> None:
    """The `test` matrix's four cells are accepted only because `test-macos` is on record.

    Taking that record away leaves `macos-aarch64` a platform the integration
    job omits with nothing excusing it.
    """
    broken = tree()
    broken.edit(
        "repo-policy.toml", 'carrier = "ci.yml:test-macos"\n', 'carrier = "ci.yml:nothing"\n'
    )

    findings = integration_tier(broken.repo)

    refused(findings, "omits platform `macos-aarch64`")


def test_a_conditional_tier_step_is_refused(tree: Callable[[], Tree]) -> None:
    """The tier runs on every change even when cleanup has its own condition."""
    broken = tree()
    broken.edit(
        CI,
        "      - run: just ci-test\n",
        "      - if: github.event_name == 'push'\n        run: just ci-test\n",
    )

    findings = integration_tier(broken.repo)

    refused(findings, "just ci-test` under the condition")


def test_a_step_whose_recipe_no_longer_runs_the_tier_is_refused(tree: Callable[[], Tree]) -> None:
    """The `test` jobs run the tier from `just ci-test`; a recipe chain dropping it drops it."""
    broken = tree()
    broken.edit("justfile", "then just ci-integration & integrated", "then true & integrated")

    findings = integration_tier(broken.repo)

    refused(findings, "does not run `just test-integration`")


def test_a_bring_up_after_the_step_running_the_tier_is_refused(tree: Callable[[], Tree]) -> None:
    """The printer is up before the step that runs the tier beside the end-to-end tier."""
    broken = tree()
    broken.edit(
        CI,
        "      - run: just octoprint-up\n      - run: just ci-test\n",
        "      - run: just ci-test\n      - run: just octoprint-up\n",
    )

    findings = integration_tier(broken.repo)

    refused(findings, "out of order: the tier runs between the bring-up and the bring-down")


def test_job_scratch_cleanup_may_run_after_a_failed_tier(tree: Callable[[], Tree]) -> None:
    """The real policy accepts the named host cleanup alongside printer teardown."""
    allowed = tree()
    allowed.edit(
        CI,
        "        run: just octoprint-down\n",
        "        run: just octoprint-down\n"
        "      - if: always()\n        run: just runner-temp cleanup\n",
    )
    accepted(integration_tier(allowed.repo), describing="ownership-safe host cleanup")


def test_an_upload_skipped_on_some_changes_is_refused(tree: Callable[[], Tree]) -> None:
    """Only `failure()` and `always()` admit an upload: any other condition is a narrowing."""
    broken = tree()
    broken.edit(
        CI,
        "      - if: failure()\n        uses: actions/upload-artifact@v4\n",
        "      - if: github.event_name == 'push'\n        uses: actions/upload-artifact@v4\n",
    )
    refused(integration_tier(broken.repo), "actions/upload-artifact@v4` under the condition")


#: The integration job's bring-up step, which follows its restore of the release
#: program its `just ci-test` step builds over where the key no longer holds.
BRING_UP_STEP = "      - run: just octoprint-up\n"
#: Its restore of that program, as committed.
RELEASE_PROGRAM_RESTORE = (
    "      - uses: actions/cache/restore@v4\n        with:\n          path: .release-program\n"
)


def test_a_cache_save_taken_only_on_main_is_accepted(tree: Callable[[], Tree]) -> None:
    """A save verifies nothing, so a run that skips it skips no part of the tier.

    The committed job saves no cache — `warm.yml` does — so the save is added.
    """
    allowed = tree()
    _integration_matrix_entry(
        allowed,
        BRING_UP_STEP,
        BRING_UP_STEP + "      - if: github.ref == 'refs/heads/main'\n"
        "        uses: actions/cache/save@v4\n"
        "        with:\n"
        "          path: .release-program\n"
        "          key: release-program-${{ matrix.platform.id }}\n",
    )

    accepted(integration_tier(allowed.repo), describing="a main-only release-program save")


def test_an_upload_that_always_runs_is_admitted_and_no_other_step_is(
    tree: Callable[[], Tree],
) -> None:
    """`always()` skips no upload, so it is admitted there and still refused elsewhere."""
    upload = "      - if: failure()\n        uses: actions/upload-artifact@v4\n"
    admitted = tree()
    admitted.edit(CI, upload, upload.replace("failure()", "always()"))
    accepted(integration_tier(admitted.repo), describing="an upload under `always()`")

    broken = tree()
    broken.edit(
        CI,
        upload,
        upload.replace("failure()", "always()").replace("upload-artifact", "download-artifact"),
    )
    refused(integration_tier(broken.repo), "actions/download-artifact@v4` under the condition")


def test_a_conditional_cache_restore_is_still_refused(tree: Callable[[], Tree]) -> None:
    """The exception is the save alone: a restore under a condition still narrows the run."""
    broken = tree()
    _integration_matrix_entry(
        broken,
        RELEASE_PROGRAM_RESTORE,
        "      - if: github.event_name == 'push'\n"
        "        uses: actions/cache/restore@v4\n        with:\n          path: .release-program\n",
    )

    refused(integration_tier(broken.repo), "actions/cache/restore@v4` under the condition")


@pytest.mark.parametrize(
    ("command", "condition"),
    [("just bootstrap", "always()"), ("just runner-temp cleanup", "success()")],
)
def test_host_cleanup_exception_neither_skips_cleanup_nor_admits_other_steps(
    tree: Callable[[], Tree], command: str, condition: str
) -> None:
    """Only the named cleanup with unconditional failure handling earns the exception."""
    broken = tree()
    broken.edit(
        CI,
        "        run: just octoprint-down\n",
        f"        run: just octoprint-down\n      - if: {condition}\n        run: {command}\n",
    )
    refused(integration_tier(broken.repo), f"{command}` under the condition")


def test_a_graph_that_leaves_the_tier_parallelisable_is_refused(
    tree: Callable[[], Tree],
) -> None:
    """One printer, so no two of the tier's tasks may run at once."""
    broken = tree()
    broken.edit(
        "nx.json",
        '"test-integration": { "cache": false, "parallelism": false }',
        '"test-integration": { "cache": false }',
    )

    findings = integration_tier(broken.repo)

    refused(findings, 'does not declare the `test-integration` target `"parallelism": false`')


def test_a_project_overriding_the_tier_s_parallelism_is_refused(
    tree: Callable[[], Tree],
) -> None:
    """A project that took the declaration back would drive the one machine anyway."""
    broken = tree()
    broken.edit(
        "tools/octoprint-env/project.json",
        '"test-integration": { "command"',
        '"test-integration": { "parallelism": true, "command"',
    )

    findings = integration_tier(broken.repo)

    refused(findings, "octoprint-env's `test-integration` target overrides `parallelism`")
