"""Prepare and audit one real run of superseded Cargo test output for the budget."""

from __future__ import annotations

import json
import os
import stat
import sys
import time
from pathlib import Path
from typing import NamedTuple

from repo_checks.shell import run

ROOT = Path(__file__).resolve().parents[1]
CONTAINERS = frozenset({"deps", ".fingerprint", "build", "incremental"})


class Entry(NamedTuple):
    """Filesystem identity relevant to detecting one build's output changes."""

    mtime_ns: int
    size: int
    mode: int


type Snapshot = dict[str, Entry]


def snapshot(target: Path) -> Snapshot:
    """Record prunable entries without descending through symlinks."""
    result: Snapshot = {}
    for directory, dirs, files in target.walk(follow_symlinks=False):
        dirs[:] = [name for name in dirs if not (directory / name).is_symlink()]
        relative = directory.relative_to(target)
        # Container roots are shared across configurations; only their children
        # belong to builds. Include symlink nodes, but never follow or age them.
        if not CONTAINERS.intersection(relative.parts):
            continue
        for name in [*dirs, *files]:
            path = directory / name
            metadata = path.lstat()
            result[path.relative_to(target).as_posix()] = Entry(
                metadata.st_mtime_ns,
                metadata.st_size,
                metadata.st_mode,
            )
    return result


def age_created(target: Path, before: Snapshot, after: Snapshot) -> set[str]:
    """Backdate only entries the alternative build created or modified."""
    created = {name for name, value in after.items() if before.get(name) != value}
    # Older than both the retention window and every pre-existing build, so
    # an already-cached ordinary build remains newer than the alternative.
    oldest = min([time.time_ns(), *(value.mtime_ns for value in before.values())])
    aged = oldest - 3 * 24 * 60 * 60 * 1_000_000_000
    for name in sorted(created, reverse=True):
        if not stat.S_ISLNK(after[name].mode):
            # Windows cannot disable following links for utime. Links were
            # excluded above; use that platform's supported mode for entries.
            os.utime(
                target / name,
                ns=(aged, aged),
                follow_symlinks=os.utime not in os.supports_follow_symlinks,
            )
    return created


def audit(before: Snapshot, after: Snapshot, alternative: set[str], ordinary: set[str]) -> set[str]:
    """Refuse a meaningless pass or any removal outside the alternative build.

    Raises:
        ValueError: If the workload removed nothing or lost unrelated output.
    """
    removed = before.keys() - after.keys()
    if not removed:
        msg = "timed pass removed no alternative build entries"
        raise ValueError(msg)
    if unexpected := removed - alternative:
        msg = f"timed pass removed entries outside the alternative build: {sorted(unexpected)}"
        raise ValueError(msg)
    if missing := ordinary - after.keys():
        msg = f"timed pass removed ordinary build entries: {sorted(missing)}"
        raise ValueError(msg)
    return removed


def command(argv: list[str], environment: dict[str, str], evidence: Path, name: str) -> None:
    """Run a real command, retaining its full output and exposing failures.

    Raises:
        RuntimeError: If the command fails.
    """
    print(f"pool-maintenance: {name}", file=sys.stderr, flush=True)
    answer = run(argv, cwd=ROOT, env=environment)
    (evidence / f"{name}.log").write_text(answer.stdout + answer.stderr)
    if answer.returncode:
        msg = f"{name}: exit {answer.returncode}\n{answer.stdout}{answer.stderr}"
        raise RuntimeError(msg)


def main() -> None:
    """Build normally, build an alternative, clear backlog, age it, then measure."""
    evidence = ROOT / "dist" / "pool-maintenance"
    evidence.mkdir(parents=True, exist_ok=True)
    environment = dict(os.environ)
    result = Path(environment.pop("ONEBUDGETSPEC_RESULT", str(evidence / "timed.json")))
    # A target-dir override would measure a different workload than the recipe.
    if any(key in environment for key in ("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR")):
        sys.exit("pool-maintenance: unset Cargo target-dir overrides before measuring")
    # The recipe owns target selection; Cargo metadata independently verifies it.
    metadata = run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT, check=True
    )
    target = Path(json.loads(metadata.stdout)["target_directory"])
    if target != ROOT / "target":
        sys.exit(f"pool-maintenance: Cargo target {target} differs from the declared recipe")
    # One workspace-wide instrumented nextest test-target compilation, without
    # executing tests. The gate compiles per package, so this ordinary build can
    # supersede the gate's coverage output of dependencies whose features unify
    # differently; that is backlog, so it is built before the backlog pass.
    # Every pull request runs the same recipe, so code it cannot build fails
    # there rather than here. Disabling overflow checks changes metadata in this
    # same profile, giving the alternative build units the ordinary configuration
    # supersedes; unlike debug assertions it sets no `cfg` stable code can read,
    # so the alternative compiles exactly the code the ordinary build does.
    build = ["just", "build-workspace-tests"]
    command(build, environment, evidence, "ordinary")
    before = snapshot(target)
    command(
        build,
        {**environment, "CARGO_PROFILE_DEV_OVERFLOW_CHECKS": "false"},
        evidence,
        "alternative",
    )
    built = snapshot(target)
    created = {name for name, value in built.items() if before.get(name) != value}
    # Still the newest build of its units, the alternative survives this pass;
    # everything already superseded and outside the window does not. Clearing
    # backlog only now leaves just aging between it and the timed pass, so no
    # retained build crosses the retention window between the two.
    backlog = evidence / "backlog.json"
    command(
        ["just", "pool-maintenance"],
        {**environment, "ONEBUDGETSPEC_RESULT": str(backlog)},
        evidence,
        "backlog",
    )
    cleared = snapshot(target)
    if lost := created - cleared.keys():
        msg = f"backlog pass removed alternative build entries: {sorted(lost)}"
        raise ValueError(msg)
    alternative = age_created(target, before, cleared)
    ready = snapshot(target)
    ordinary = ready.keys() - alternative
    # These manifests list artifact paths including their Cargo metadata hashes.
    for name, entries in (("alternative", alternative), ("ordinary-before", ordinary)):
        (evidence / f"{name}.json").write_text(json.dumps(sorted(entries), indent=2) + "\n")
    command(
        ["just", "pool-maintenance"],
        {**environment, "ONEBUDGETSPEC_RESULT": str(result)},
        evidence,
        "timed",
    )
    after = snapshot(target)
    removed = audit(ready, after, alternative, ordinary)
    (evidence / "removed.json").write_text(json.dumps(sorted(removed), indent=2) + "\n")
    (evidence / "ordinary-after.json").write_text(
        json.dumps(sorted(ordinary.intersection(after)), indent=2) + "\n"
    )
    report = json.loads(result.read_text())
    backlog_report = json.loads(backlog.read_text())
    report["detail"] += (
        f"; untimed backlog seconds (excluded): {backlog_report['value']}"
        f"; audited alternative entries removed: {len(removed)}"
        f"; ordinary entries retained: {len(ordinary)}"
    )
    result.write_text(json.dumps(report) + "\n")
    (evidence / "result.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report), flush=True)


if __name__ == "__main__":
    main()
