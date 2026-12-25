"""`crate-package-bytes`: the largest compressed `.crate` of any publishable crate.

crates.io refuses an upload over 10,485,760 bytes, and refused
`printobserver-panels` v0.19.0 at 10.5 MiB part-way through a release. The root
`budgets.yaml` registers this line at that limit, and `ci.yml`'s `budgets` job
checks it, so a package grown past it is found on the change that grew it
rather than by the registry. Two verbs of `python -m repo_checks`:

* `crate_package_bytes_budget`, the budget's own command, which `onebudgetspec
  check` runs: every publishable crate of the workspace packaged, as `cargo
  publish` packages it, into a directory of its own, and the largest `.crate`'s
  size reported, every crate's size in the detail. A crate is publishable when
  its manifest does not set `publish = false`. `PRINTOBSERVER_PACKAGE_WORKSPACE`
  names another workspace to measure, for a suite; the one the command runs
  in, which is the repository's own, is the default.
* `crate_package_budget`, through `just crate-package-budget`, the `budgets`
  job's step: the onebudgetspec check of this line, failing over it on any
  event, because a release is cut from `main` and the registry refuses an
  oversized package whatever started the run.

Nothing is verified by building: the package's size does not depend on it, and
the `test` jobs build every crate.
"""

from __future__ import annotations

import json
import os
import sys
import tempfile
from collections.abc import Mapping
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import cast

from onebudgetspec_sdk import OnebudgetspecError, check, report

from repo_checks.model import Repo
from repo_checks.shell import run

#: The budget's id in the root `budgets.yaml`.
PACKAGE_BYTES = "crate-package-bytes"
BUDGETS = "budgets.yaml"
#: The variable naming a workspace other than the repository's to measure.
WORKSPACE = "PRINTOBSERVER_PACKAGE_WORKSPACE"
#: Seconds packaging the whole workspace may take: resolving the lockfile reads
#: the registry's index.
TIMEOUT = 600

#: The exit statuses: within, over, and a refusal or a measurement error.
WITHIN, OVER, REFUSED = 0, 1, 2


class PackageError(ValueError):
    """Why the packages cannot be measured, in words naming what failed."""


@dataclass(frozen=True, slots=True)
class Packaged:
    """One publishable crate's package and its compressed size."""

    name: str
    version: str
    bytes: int


@dataclass(frozen=True, slots=True)
class PackageSizes:
    """The figure — the largest package — and every package beside it."""

    largest: str
    bytes: int
    packages: tuple[Packaged, ...]

    def detail(self) -> str:
        """The breakdown as the JSON document onebudgetspec carries as the result's detail."""
        return json.dumps(asdict(self), sort_keys=True)


def publishable(workspace: Path) -> list[tuple[str, str]]:
    """Each workspace member that may be published, as its name and version.

    Raises:
        PackageError: If cargo cannot read the workspace's metadata.
    """
    answered = run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--offline"],
        cwd=workspace,
        timeout=TIMEOUT,
    )
    if answered.returncode != 0:
        msg = f"cargo metadata in {workspace} failed: {answered.stderr.strip()}"
        raise PackageError(msg)
    metadata = cast("Mapping[str, object]", json.loads(answered.stdout))
    members = set(cast("list[str]", metadata["workspace_members"]))
    crates: list[tuple[str, str]] = []
    for entry in cast("list[Mapping[str, object]]", metadata["packages"]):
        # `publish` is null for any registry, and an empty list for none.
        if entry["id"] not in members or entry.get("publish") == []:
            continue
        crates.append((cast("str", entry["name"]), cast("str", entry["version"])))
    if not crates:
        msg = f"the workspace at {workspace} has no publishable crate to package"
        raise PackageError(msg)
    return sorted(crates)


def package_sizes(workspace: Path) -> PackageSizes:
    """Package every publishable crate of `workspace` and measure each `.crate`.

    Raises:
        PackageError: If the workspace cannot be read, cargo cannot package it,
            or a package it names is not where cargo writes one.
    """
    crates = publishable(workspace)
    with tempfile.TemporaryDirectory(prefix="crate-packages-") as directory:
        target = Path(directory)
        selected = [argument for name, _ in crates for argument in ("-p", name)]
        answered = run(
            [
                "cargo",
                "package",
                "--no-verify",
                "--allow-dirty",
                "--target-dir",
                str(target),
                *selected,
            ],
            cwd=workspace,
            timeout=TIMEOUT,
        )
        if answered.returncode != 0:
            msg = f"cargo package in {workspace} failed: {answered.stderr.strip()}"
            raise PackageError(msg)
        packages: list[Packaged] = []
        for name, version in crates:
            crate = target / "package" / f"{name}-{version}.crate"
            if not crate.is_file():
                msg = f"cargo package wrote no {crate.name} under {target / 'package'}"
                raise PackageError(msg)
            packages.append(Packaged(name, version, crate.stat().st_size))
    largest = max(packages, key=lambda one: one.bytes)
    return PackageSizes(largest.name, largest.bytes, tuple(packages))


def workspace_of(environ: Mapping[str, str]) -> Path:
    """The workspace to measure: the one the variable names, or the one it runs in.

    `onebudgetspec check` runs the command from the repository's root.
    """
    named = environ.get(WORKSPACE, "").strip()
    return Path(named) if named else Path.cwd()


def measure(environ: Mapping[str, str] | None = None) -> int:
    """`crate-package-bytes`' command: report the figure and its breakdown, or refuse naming why."""
    environment = os.environ if environ is None else environ
    try:
        figure = package_sizes(workspace_of(environment))
    except PackageError as error:
        print(f"{PACKAGE_BYTES}: refused: {error}", file=sys.stderr)
        return REFUSED
    for package in figure.packages:
        print(
            f"{PACKAGE_BYTES}: {package.name} {package.version}: {package.bytes} bytes",
            file=sys.stderr,
        )
    report(float(figure.bytes), figure.detail())
    return 0


def check_budget(repo: Repo, save_results: Path | None = None) -> int:
    """The `budgets` job's step: the line checked, and enforced on every event.

    The check's report is saved to `save_results` whatever the verdict, where one is named.
    """
    try:
        results = check(
            paths=[BUDGETS], ids=[PACKAGE_BYTES], cwd=repo.root, save_results=save_results
        ).results
    except OnebudgetspecError as error:
        print(f"{PACKAGE_BYTES}: refused: {error}", file=sys.stderr)
        return REFUSED
    exit_status = WITHIN
    for result in results:
        if result.verdict == "error" or result.actual is None:
            print(f"{result.id}: error: {result.error}", file=sys.stderr)
            exit_status = REFUSED
            continue
        figure = f"{result.actual:.0f} {result.unit} against {result.threshold:.0f}"
        # Every package's size, within or over: what a release is about to upload.
        if result.detail:
            for package in json.loads(result.detail).get("packages", []):
                print(
                    f"{result.id}: {package['name']} {package['version']}: {package['bytes']} bytes"
                )
        if result.verdict == "within":
            print(f"{result.id}: within: {figure}")
            continue
        print(
            f"{result.id}: over: {figure}. crates.io refuses a package this large; leave "
            f"what no dependent needs out of the largest crate's package with its "
            f"manifest's `exclude`.",
            file=sys.stderr,
        )
        exit_status = max(exit_status, OVER)
    return exit_status
