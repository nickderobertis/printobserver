"""`python -m repo_checks` — this repository's checks and hook commands.

Silent on success. On failure every finding is printed as one line naming the
check and what disagreed.
"""

from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path
from typing import NamedTuple, Protocol

from repo_checks import (
    ci_budgets,
    commands,
    crate_packages,
    gate_tier,
    gh_release,
    git_lfs_release,
    just_pin,
    powershell_release,
    release_plz_release,
    release_probes,
    telemetry_budget,
    windows_lint,
)
from repo_checks.checks_integration import integration_tier
from repo_checks.checks_suppressions import suppressions
from repo_checks.model import Repo
from repo_checks.registry import ALL, CHECKS, WORKFLOW_CHECKS


class _Installer(Protocol):
    """What every release installer takes: the release, a directory, and where to fetch it."""

    def __call__(self, version: str, into: Path | None = None, *, releases: str) -> int: ...


class Installer(NamedTuple):
    """One install verb: what it runs, and the producer's address it fetches by default."""

    install: _Installer
    producer: str


# The verbs that download a release: the only verbs `--releases` and `--into`
# mean anything to.
INSTALLERS = {
    "install-gh": Installer(gh_release.install_gh, gh_release.RELEASES),
    "install-git-lfs": Installer(git_lfs_release.install_git_lfs, git_lfs_release.RELEASES),
    "install-release-plz": Installer(
        release_plz_release.install_release_plz, release_plz_release.RELEASES
    ),
    "install-powershell": Installer(
        powershell_release.install_powershell, powershell_release.RELEASES
    ),
}

COMMANDS = (
    "check-justfile",
    "install-tools",
    *INSTALLERS,
    "tool-version",
    "install-hooks",
    "commit-msg",
    "pr-title",
    "coverage",
    "coverage-combine",
    "lint-windows-target",
    "docs-schemas-write",
    "probe-registries",
    "ci_check_time_budget",
    "ci_job_count_budget",
    "ci_budgets",
    "crate_package_bytes_budget",
    "crate_package_budget",
    "telemetry_budget",
)

# The verbs that check a budget and can save its report: the only verbs
# `--save-results` means anything to.
BUDGET_CHECKS = ("ci_budgets", "crate_package_budget")

# The checks that read a base revision as well as the tree: what a change adds,
# and what it takes away.
BASE_AWARE = {"suppressions": suppressions, "integration-tier": integration_tier}


def _into(named: str | None) -> Path | None:
    """The directory an install verb was pointed at, absolute, or none for its own default.

    Resolved here rather than taken as written, because one of these installs
    leaves a symlink: PowerShell's runtime is unpacked beside the directory the
    caller named and `pwsh` inside it is linked into that directory, so a
    relative `--into bin` would make a link at `bin/pwsh` whose target
    `share/powershell-<release>/pwsh` resolves from `bin/` — under itself,
    where nothing is. The verb would exit zero having left a broken link. It is
    also what makes the "not on PATH" line these verbs print compare the
    directory against PATH's own absolute entries rather than against a name.
    """
    return Path(named).resolve() if named is not None else None


def _saved(named: str | None) -> Path | None:
    """The file a budget check's report is saved to, or none where no file is named."""
    return Path(named) if named is not None else None


def main(argv: list[str] | None = None) -> int:
    """Run one check, one group of checks, or one command."""
    parser = argparse.ArgumentParser(prog="repo-check", description=__doc__)
    parser.add_argument(
        "name",
        help=f"one of: all, workflows, {', '.join(sorted(ALL))}, {', '.join(COMMANDS)}",
    )
    parser.add_argument(
        "argument",
        nargs="?",
        help=(
            "the commit-message file, for commit-msg; the telemetry file, for "
            "telemetry_budget; the tool, for "
            "tool-version and "
            "install-tools; the release, for install-gh, install-git-lfs, "
            "install-release-plz and install-powershell"
        ),
    )
    parser.add_argument(
        "figure",
        nargs="?",
        help="the figure the telemetry file records to report, for telemetry_budget",
    )
    parser.add_argument("--root", default=".", help="the tree to read (default: the cwd)")
    parser.add_argument("--base", default=None, help="a base revision to compare a change against")
    parser.add_argument(
        "--releases",
        default=None,
        help=(
            "where install-gh, install-git-lfs, install-release-plz or install-powershell "
            "downloads its artifacts "
            "from, its producer's own "
            "forge by default. Only an https address or a loopback one is fetched, which is "
            "what lets a suite serve an installer a stand-in release over real HTTP"
        ),
    )
    parser.add_argument(
        "--into",
        default=None,
        help=(
            "the directory install-gh, install-git-lfs, install-release-plz or install-powershell "
            "puts the "
            "program in, its own default otherwise"
        ),
    )
    parser.add_argument(
        "--tier",
        default=None,
        help=(
            "for coverage: the gate tier whose tests the report is over — `affected` scopes "
            "it to the projects that run reached, `all` (the default) is every project"
        ),
    )
    parser.add_argument(
        "--save-results",
        default=None,
        help=(
            "for ci_budgets and crate_package_budget: the file under the tree to save the "
            "budget check's report to, whatever its verdict"
        ),
    )
    parsed = parser.parse_args(argv)
    if parsed.save_results is not None:
        if parsed.name not in BUDGET_CHECKS:
            parser.error(f"--save-results can only be used with {' or '.join(BUDGET_CHECKS)}")
        if not parsed.save_results.strip():
            parser.error("--save-results needs a nonempty value")
    if parsed.tier is not None and parsed.name != "coverage":
        parser.error("--tier can only be used with coverage")
    if parsed.figure is not None and parsed.name != "telemetry_budget":
        parser.error("a figure can only be given to telemetry_budget")
    for option, value in (("--releases", parsed.releases), ("--into", parsed.into)):
        if value is not None and not value.strip():
            parser.error(f"{option} needs a nonempty value")
        if value is not None and parsed.name not in INSTALLERS:
            parser.error(f"{option} cannot be used with {parsed.name}")

    repo = Repo(Path(parsed.root))

    match parsed.name:
        case "check-justfile":
            return just_pin.check_justfile(repo)
        case "install-tools":
            return commands.install_tools(repo, parsed.argument)
        case verb if verb in INSTALLERS:
            if parsed.argument is None:
                parser.error(f"{verb} needs the release to install")
            installer = INSTALLERS[verb]
            return installer.install(
                parsed.argument,
                _into(parsed.into),
                releases=parsed.releases if parsed.releases is not None else installer.producer,
            )
        case "tool-version":
            if parsed.argument is None:
                parser.error("tool-version needs the command of a toolchain tool")
            return commands.tool_version(repo, parsed.argument)
        case "install-hooks":
            return commands.install_hooks(repo)
        case "docs-schemas-write":
            return commands.docs_schemas_write(repo)
        case "coverage":
            if parsed.tier is None:
                return commands.coverage(repo)
            try:
                measured = commands.measured_for(repo, parsed.tier)
            except gate_tier.TierError as error:
                print(f"coverage: refused: {error}", file=sys.stderr)
                return gate_tier.REFUSED
            kept = os.environ.get(commands.COVERAGE_KEEP, "").strip()
            return commands.coverage(repo, measured, Path(kept) if kept else None)
        case "coverage-combine":
            if parsed.argument is None:
                parser.error("coverage-combine needs the directory the CI jobs' data is in")
            return commands.coverage_combine(repo, Path(parsed.argument))
        case "probe-registries":
            return release_probes.probe_registries(repo)
        case "ci_check_time_budget":
            return ci_budgets.measure_check_time()
        case "ci_job_count_budget":
            return ci_budgets.measure_job_count()
        case "ci_budgets":
            return ci_budgets.check_budgets(repo, save_results=_saved(parsed.save_results))
        case "crate_package_bytes_budget":
            return crate_packages.measure()
        case "crate_package_budget":
            return crate_packages.check_budget(repo, _saved(parsed.save_results))
        case "telemetry_budget":
            return telemetry_budget.measure(parsed.argument, parsed.figure)
        case "lint-windows-target":
            return windows_lint.lint_windows_target(repo)
        case "pr-title":
            return commands.pr_title(repo)
        case "commit-msg":
            if parsed.argument is None:
                parser.error("commit-msg needs the path to the commit message file")
            return commands.commit_msg(repo, Path(parsed.argument))
        case "all":
            selected = CHECKS
        case "workflows":
            selected = WORKFLOW_CHECKS
        case name if name in ALL:
            selected = {name: ALL[name]}
        case _:
            parser.error(f"unknown check {parsed.name!r}")

    findings: list[str] = []
    for name, check in selected.items():
        results = BASE_AWARE[name](repo, parsed.base) if name in BASE_AWARE else check(repo)
        findings.extend(f"{name}: {finding}" for finding in results)

    for finding in findings:
        print(finding, file=sys.stderr)
    return 1 if findings else 0


if __name__ == "__main__":
    raise SystemExit(main())
