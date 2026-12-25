"""The pinned forge files the test tiers read are kept across CI runs, and read from what was kept.

What the workflows restore is taken from their own committed steps: the path
their restore step names is where a kept copy is put here, as that step puts
it, and the real contract tests and the real installers then run with every
fetch refused by a proxy that records what it was asked for. The forge itself
is reached only where this host keeps no copy yet, by the same download those
tests make.
"""

from __future__ import annotations

import os
import platform
import shutil
import sys
import threading
from collections.abc import Callable, Iterator
from http.server import BaseHTTPRequestHandler
from pathlib import Path
from typing import Any

import pytest
from conftest import REPO_ROOT
from release_artifacts import pinned_files
from release_artifacts.__main__ import main
from release_artifacts.pinned_files import DESCRIPTION
from repo_checks import git_lfs_release, release_plz_release
from repo_checks.expect import contains, equal, truth
from repo_checks.loopback import LoopbackServer
from repo_checks.model import Repo, toolchain_tools
from repo_checks.parsing import jobs_of, load_workflow, steps_of
from repo_checks.platforms import supported
from repo_checks.shell import run
from repo_checks.verified_download import KEPT, InstallerError, Pinned, kept

#: The contract tests, and what a copy of the tree needs to run them.
CONTRACT_TESTS = "tools/release-artifacts/tests/test_github_issues_contract.py"
CLOSURE = ("pyproject.toml", "repo-policy.toml", "AGENTS.md", "Cargo.toml", "tools/")

#: The recipes that run a side of the gate's test tiers in a job.
TIERS = ("just ci-lint", "just ci-test", "just ci-warm")
#: The jobs whose recipe runs the contract tests, whose project every platform runs.
CONTRACT_JOBS = {("ci.yml", "test"), ("ci.yml", "test-macos"), ("warm.yml", "warm")}

KEY_STEP = 'just pinned-files-key >> "$GITHUB_OUTPUT"'


@pytest.fixture
def refused(monkeypatch: pytest.MonkeyPatch) -> Iterator[list[str]]:
    """Every fetch this process or a child makes is refused, and what each asked for."""
    asked: list[str] = []

    class Refusing(BaseHTTPRequestHandler):
        def do_CONNECT(self) -> None:
            asked.append(self.path)
            self.send_error(403)

        def log_message(self, format: str, *args: object) -> None:
            """Say nothing."""

    server = LoopbackServer(Refusing)
    serving = threading.Thread(target=server.serve_forever, daemon=True)
    serving.start()
    for spelled in ("https_proxy", "HTTPS_PROXY"):
        monkeypatch.setenv(spelled, f"http://127.0.0.1:{server.server_address[1]}")
    for spelled in ("no_proxy", "NO_PROXY"):
        monkeypatch.delenv(spelled, raising=False)
    try:
        yield asked
    finally:
        server.shutdown()
        server.server_close()
        serving.join()


def _caching(steps: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """A job's four steps keeping the pinned files, in the order it runs them."""
    return [step for step in steps if "pinned-files" in str(step)]


def _tier_jobs() -> dict[tuple[str, str], list[dict[str, Any]]]:
    """The steps of every job, in any workflow, that runs a side of the test tiers."""
    return {
        (path.name, name): steps_of(job)
        for path in sorted((REPO_ROOT / ".github" / "workflows").glob("*.yml"))
        for name, job in jobs_of(load_workflow(path)).items()
        if any(str(step.get("run", "")).strip() in TIERS for step in steps_of(job))
    }


def _restored_path() -> str:
    """The path `ci.yml`'s `test` job restores the kept copies at."""
    steps = _caching(_tier_jobs()["ci.yml", "test"])
    return next(
        step["with"]["path"]
        for step in steps
        if str(step.get("uses", "")).startswith("actions/cache/restore@")
    )


def test_the_contract_tests_read_the_copy_the_restore_step_puts_back_and_fetch_nothing(
    tmp_path: Path, request: pytest.FixtureRequest
) -> None:
    """A fresh checkout, the kept copy restored at the step's path, and the forge refused."""
    kept(DESCRIPTION)
    # What an earlier run's save step put in the cache: the directory's entry.
    entry = tmp_path / "cache-entry"
    entry.mkdir()
    shutil.copy2(KEPT / DESCRIPTION.file, entry)
    checkout = tmp_path / "checkout"
    for name in run(
        ["git", "ls-files", "-co", "--exclude-standard", "--", *CLOSURE], cwd=REPO_ROOT, check=True
    ).stdout.splitlines():
        if (REPO_ROOT / name).is_file():
            (checkout / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(REPO_ROOT / name, checkout / name)

    shutil.copytree(entry, checkout / _restored_path())
    asked = request.getfixturevalue("refused")
    ran = run(
        [sys.executable, "-m", "pytest", "-p", "no:cacheprovider", "-rA", CONTRACT_TESTS],
        cwd=checkout,
        env={
            **{k: v for k, v in os.environ.items() if not k.startswith(("COV", "PYTEST"))},
            "PYTHONPATH": "",
        },
        timeout=300,
    )

    equal(ran.returncode, 0, describing=f"the contract tests' exit:\n{ran.stdout}{ran.stderr}")
    contains(ran.stdout, "PASSED", describing="what the contract tests reported")
    equal(asked, [], describing="what they asked the network for")


@pytest.mark.parametrize("copy", ["missing", "damaged"])
def test_a_copy_that_is_missing_or_not_the_pinned_bytes_is_fetched_rather_than_read(
    copy: str, tmp_path: Path, refused: list[str], monkeypatch: pytest.MonkeyPatch
) -> None:
    """The refusal above is a real one: without the verified copy, the forge is asked."""
    monkeypatch.setattr("repo_checks.verified_download.RETRY_WAITS", ())
    if copy == "damaged":
        (tmp_path / DESCRIPTION.file).write_bytes(b"{}")

    with pytest.raises(InstallerError) as raised:
        kept(DESCRIPTION, into=tmp_path)

    contains(str(raised.value), f"{DESCRIPTION.url} could not be downloaded")
    equal(refused, ["github.com:443"], describing="what was asked of the network")


def _held(command: str) -> str:
    """The release `repo-policy.toml` holds a tool at."""
    return next(
        str(tool.version) for tool in toolchain_tools(Repo(REPO_ROOT)) if tool.command == command
    )


def _release_plz() -> tuple[Pinned | None, Callable[[Path], Path]]:
    archive = release_plz_release.archive_for(
        _held("release-plz"), sys.platform, platform.machine()
    )
    return archive.pinned, lambda into: release_plz_release.install(archive, into)


def _git_lfs() -> tuple[Pinned | None, Callable[[Path], Path]]:
    archive = git_lfs_release.archive_for(_held("git-lfs"), sys.platform, platform.machine())
    return archive.pinned, lambda into: git_lfs_release.install(archive, into)


@pytest.mark.parametrize(
    ("command", "installing"), [("release-plz", _release_plz), ("git-lfs", _git_lfs)]
)
def test_a_held_program_is_installed_from_its_kept_archive_and_fetches_nothing(
    command: str,
    installing: Callable[[], tuple[Pinned | None, Callable[[Path], Path]]],
    tmp_path: Path,
    request: pytest.FixtureRequest,
) -> None:
    """The real archive of the held release, installed with the forge refused, and run."""
    pinned, install = installing()
    if pinned is None:
        pytest.fail(f"no digest is committed for the held {command} on this host")
    kept(pinned)
    asked = request.getfixturevalue("refused")

    installed = install(tmp_path / "bin")

    contains(run([str(installed), "--version"], check=True).stdout, _held(command))
    equal(asked, [], describing="what the install asked the network for")


def test_every_job_running_the_test_tiers_restores_the_files_and_saves_them_on_a_miss() -> None:
    """Each carries the same four steps before its tier: the key, restore, fetch and save."""
    jobs = _tier_jobs()
    equal(
        sorted(jobs),
        sorted({("ci.yml", "lint"), *CONTRACT_JOBS}),
        describing="the jobs running a side of the test tiers",
    )
    for (workflow, name), steps in jobs.items():
        where = f"{workflow}'s `{name}`"
        found = _caching(steps)
        equal(len(found), 4, describing=f"{where}'s steps keeping the pinned files")
        keyed, restore, fetch, save = found
        equal(keyed["run"], KEY_STEP, describing=f"{where}'s key step")
        equal(restore["uses"], "actions/cache/restore@v4", describing=f"{where}'s restore")
        equal(fetch["run"], "just pinned-files", describing=f"{where}'s fetch")
        equal(save["uses"], "actions/cache/save@v4", describing=f"{where}'s save")
        equal(
            save["if"],
            f"steps.{restore['id']}.outputs.cache-hit != 'true'",
            describing=f"when {where} saves",
        )
        equal(save["with"], restore["with"], describing=f"what {where} saves, as it restores it")
        equal(
            restore["with"],
            {
                "path": KEPT.relative_to(REPO_ROOT).as_posix(),
                "key": f"pinned-files-${{{{ steps.{keyed['id']}.outputs.key }}}}",
            },
            describing=f"what {where} restores",
        )
        tier = next(i for i, step in enumerate(steps) if str(step.get("run", "")) in TIERS)
        truth(steps.index(save) < tier, describing=f"{where} keeping the files before its tier")


def test_the_key_moves_with_any_pinned_address_or_digest(
    capsys: pytest.CaptureFixture[str],
) -> None:
    """The printed key is of every pin, so an entry is never read for another set of files."""
    files = pinned_files.pinned_files(Repo(REPO_ROOT))
    equal(main(["pinned-files-key", "--root", str(REPO_ROOT)]), 0)
    printed = capsys.readouterr().out
    equal(printed, f"key={pinned_files.key(files)}\n", describing="the line a step appends")
    truth(DESCRIPTION in files, describing="GitHub's REST description among the pinned files")

    for moved in (
        Pinned(f"{DESCRIPTION.url}?", DESCRIPTION.name, DESCRIPTION.sha256, DESCRIPTION.source),
        Pinned(DESCRIPTION.url, DESCRIPTION.name, "0" * 64, DESCRIPTION.source),
    ):
        changed = tuple(moved if pinned is DESCRIPTION else pinned for pinned in files)
        truth(
            pinned_files.key(changed) != pinned_files.key(files),
            describing=f"a new key for {moved}",
        )


def test_every_supported_platforms_archives_are_pinned() -> None:
    """A platform with no digest committed at the held release would fetch on every run."""
    platforms = len(supported(Repo(REPO_ROOT)))
    names = [pinned.name for pinned in pinned_files.pinned_files(Repo(REPO_ROOT))]
    for command in ("release-plz", "git-lfs"):
        equal(
            sum(name.startswith(command) for name in names),
            platforms,
            describing=f"the {command} archives pinned: {names}",
        )


def test_the_recipe_downloads_only_what_is_not_kept(
    capsys: pytest.CaptureFixture[str],
    monkeypatch: pytest.MonkeyPatch,
    request: pytest.FixtureRequest,
) -> None:
    """Over a file already kept, the command behind `just pinned-files` asks for nothing."""
    kept(DESCRIPTION)
    # The one file the contract tests need, so a host keeping none fetches no more for this.
    monkeypatch.setattr(pinned_files, "pinned_files", lambda repo: (DESCRIPTION,))
    asked = request.getfixturevalue("refused")

    equal(main(["pinned-files", "--root", str(REPO_ROOT)]), 0)

    contains(capsys.readouterr().err, "pinned files: 1 kept, 0 downloaded")
    equal(asked, [], describing="what it asked the network for")
