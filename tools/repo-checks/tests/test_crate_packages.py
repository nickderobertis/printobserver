"""The `crate-package-bytes` budget, measured by packaging real workspaces with cargo.

Each test writes a cargo workspace of its own — one crate carrying a file of
random bytes, which no compression shrinks, and one carrying none — and drives
the real `onebudgetspec check` of the committed `budgets.yaml`, which runs the
budget's registered command the way the `budgets` job's step does, pointed at
that workspace. The verdict is the one crates.io's upload limit would give.
"""

from __future__ import annotations

import json
import os
from collections.abc import Callable
from pathlib import Path

import pytest
from onebudgetspec_sdk import list_budgets
from repo_checks.crate_packages import (
    OVER,
    PACKAGE_BYTES,
    REFUSED,
    WITHIN,
    WORKSPACE,
    check_budget,
    package_sizes,
)
from repo_checks.expect import contains, equal, truth
from repo_checks.model import Repo
from treecopy import REPO_ROOT

#: crates.io's upload limit, in bytes.
CRATES_IO_LIMIT = 10_485_760
PACKAGES = os.pathsep.join(
    str(REPO_ROOT / package)
    for package in (
        "tools/repo-checks/src",
        "tools/contract-codegen/src",
        "tools/release-artifacts/src",
    )
)


def crate(workspace: Path, name: str, *, carried: int = 0, publish: bool = True) -> None:
    """One crate of `workspace`, carrying `carried` random bytes in its package."""
    root = workspace / name
    (root / "src").mkdir(parents=True)
    (root / "src" / "lib.rs").write_text("//! A crate.\n", encoding="utf-8")
    manifest = [
        "[package]",
        f'name = "{name}"',
        'version = "0.1.0"',
        'edition = "2021"',
        'description = "A crate whose package is measured."',
        'license = "MIT"',
    ]
    if not publish:
        manifest.append("publish = false")
    (root / "Cargo.toml").write_text("\n".join(manifest) + "\n", encoding="utf-8")
    if carried:
        (root / "assets").mkdir()
        (root / "assets" / "noise.bin").write_bytes(os.urandom(carried))


def workspace(directory: Path, crates: list[str]) -> Path:
    """A cargo workspace of `crates` under `directory`."""
    directory.mkdir()
    members = ", ".join(f'"{name}"' for name in crates)
    (directory / "Cargo.toml").write_text(
        f'[workspace]\nmembers = [{members}]\nresolver = "2"\n', encoding="utf-8"
    )
    return directory


@pytest.fixture
def checked(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> Callable[[Path], int]:
    """The `budgets` job's step over one workspace, as the job runs it.

    Whatever it answers, it saves the line's report, which this holds it to.
    """

    def run(measured: Path) -> int:
        monkeypatch.setenv(WORKSPACE, str(measured))
        monkeypatch.setenv("PYTHONPATH", PACKAGES)
        monkeypatch.delenv("ONEBUDGETSPEC_RESULT", raising=False)
        saved = tmp_path / "budget-reports" / "crate-package.json"
        status = check_budget(Repo(REPO_ROOT), saved)
        results = json.loads(saved.read_text(encoding="utf-8"))["results"]
        equal([one["id"] for one in results], [PACKAGE_BYTES])
        return status

    return run


def test_a_package_over_the_registrys_limit_is_over(
    tmp_path: Path, checked: Callable[[Path], int], capsys: pytest.CaptureFixture[str]
) -> None:
    """A crate carrying more than the limit in incompressible bytes is over, and named."""
    measured = workspace(tmp_path / "over", ["heavy", "light"])
    crate(measured, "heavy", carried=CRATES_IO_LIMIT + 200_000)
    crate(measured, "light")

    equal(checked(measured), OVER)

    said = capsys.readouterr()
    contains(said.err, f"{PACKAGE_BYTES}: over: ")
    contains(said.err, f"bytes against {CRATES_IO_LIMIT}")
    contains(said.out, f"{PACKAGE_BYTES}: heavy 0.1.0: ")
    contains(said.out, f"{PACKAGE_BYTES}: light 0.1.0: ")


def test_packages_under_the_registrys_limit_are_within(
    tmp_path: Path, checked: Callable[[Path], int], capsys: pytest.CaptureFixture[str]
) -> None:
    """The same workspace with the heavy crate just under the limit is within."""
    measured = workspace(tmp_path / "under", ["heavy", "light"])
    crate(measured, "heavy", carried=CRATES_IO_LIMIT - 200_000)
    crate(measured, "light")

    equal(checked(measured), WITHIN)

    contains(capsys.readouterr().out, f"{PACKAGE_BYTES}: within: ")


def test_only_publishable_crates_are_packaged(tmp_path: Path) -> None:
    """A crate set `publish = false` is never uploaded, so it is not measured."""
    measured = workspace(tmp_path / "mixed", ["kept", "shipped"])
    crate(measured, "kept", carried=CRATES_IO_LIMIT + 200_000, publish=False)
    crate(measured, "shipped")

    sizes = package_sizes(measured)

    equal([one.name for one in sizes.packages], ["shipped"])
    truth(sizes.bytes < CRATES_IO_LIMIT, describing="the shipped crate's package is small")
    equal(json.loads(sizes.detail())["largest"], "shipped")


def test_a_workspace_cargo_cannot_package_is_an_error(
    tmp_path: Path, checked: Callable[[Path], int], capsys: pytest.CaptureFixture[str]
) -> None:
    """A workspace with nothing to publish is no figure of zero, but an error of the step."""
    measured = workspace(tmp_path / "none", ["kept"])
    crate(measured, "kept", publish=False)

    equal(checked(measured), REFUSED)

    contains(capsys.readouterr().err, f"{PACKAGE_BYTES}: error:")


def test_the_line_is_registered_at_the_registrys_limit() -> None:
    """The committed `budgets.yaml` registers the line with the command `repo_checks` answers."""
    (found,) = (
        one
        for one in list_budgets(paths=[REPO_ROOT / "budgets.yaml"]).budgets
        if one.id == PACKAGE_BYTES
    )
    equal(
        list(found.command),
        ["uv", "run", "python", "-m", "repo_checks", "crate_package_bytes_budget"],
    )
    equal((found.unit, found.direction, found.threshold), ("bytes", "max", CRATES_IO_LIMIT))
