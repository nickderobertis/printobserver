"""Every file of the forge the test tiers read at a pinned address, and the key they are kept under.

Each is pinned by its address and its SHA-256, so it never changes, and a
runner that fetched it during a test failed with the forge. `just pinned-files`
keeps a verified copy of each in `verified_download.KEPT`, where every reader
looks first; continuous integration keeps that directory in its cache under the
key `just pinned-files-key` prints, so a runner downloads one only on a miss.

The list carries every supported platform's archives rather than the host's
own, so one key names one set of files on every runner, and the macOS job,
which no `warm.yml` leg serves, restores what a Linux leg saved.
"""

from __future__ import annotations

import hashlib

from repo_checks import git_lfs_release, release_plz_release
from repo_checks.model import Repo, toolchain_tools
from repo_checks.verified_download import Pinned, held, kept

from release_artifacts.github_issues import (
    DESCRIPTION_FILE,
    DESCRIPTION_SHA256,
    DESCRIPTION_URL,
)

#: GitHub's REST description, which `test_github_issues_contract.py` reads.
DESCRIPTION = Pinned(
    url=DESCRIPTION_URL,
    name=DESCRIPTION_FILE,
    sha256=DESCRIPTION_SHA256,
    source="`github_issues.DESCRIPTION_SHA256`",
)


def pinned_files(repo: Repo) -> tuple[Pinned, ...]:
    """The description, and the held release-plz's and Git LFS's archive for each platform."""
    held = {tool.command: str(tool.version) for tool in toolchain_tools(repo)}
    release_plz, git_lfs = held["release-plz"], held["git-lfs"]
    hosts = (host.split("-") for host in git_lfs_release.DIGESTS.get(git_lfs, {}))
    carried = (
        git_lfs_release.Archive(git_lfs, system, architecture).pinned
        for system, architecture in hosts
    )
    return (
        DESCRIPTION,
        *(
            release_plz_release.Archive(release_plz, target).pinned
            for target in release_plz_release.DIGESTS.get(release_plz, {})
        ),
        *(archive for archive in carried if archive is not None),
    )


def key(files: tuple[Pinned, ...]) -> str:
    """The cache key of `files`: a digest of every address and every digest pinned."""
    pins = "".join(sorted(f"{pinned.url} {pinned.sha256}\n" for pinned in files))
    return hashlib.sha256(pins.encode()).hexdigest()


def keep(files: tuple[Pinned, ...]) -> int:
    """Keep a verified copy of each, answering how many were not kept already.

    Raises:
        InstallerError: If one that is not kept cannot be downloaded or verified.
    """
    missing = [pinned for pinned in files if held(pinned) is None]
    for pinned in missing:
        kept(pinned)
    return len(missing)
