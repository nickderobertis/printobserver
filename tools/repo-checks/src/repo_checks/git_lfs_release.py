"""One exact Git LFS release, installed from its own published archive.

The real-print cases' G-code and frames are Git LFS objects, so a clone that
fetches them, cleans a new frame into a pointer, or pushes one needs `git-lfs`.
`repo-policy.toml` holds it at one release, and `just bootstrap` puts that
release in the user's own `~/.local/bin` where a host carries no `git-lfs` at
all — no package manager and no administrator rights, the way `gh` is installed.
The archive is the host's own from the release, checked against the digest
`DIGESTS` commits for it, or for a release not listed there the `sha256sums.asc`
the same release publishes, before anything reaches a path.

The download, the digest check, the extraction and the placement are
`verified_download`'s; what this module states is what a Git LFS release calls
its archives and where in each the program is.
"""

from __future__ import annotations

import platform
import sys
from dataclasses import dataclass
from pathlib import Path

from repo_checks.model import RELEASE
from repo_checks.verified_download import (
    InstallerError,
    Pinned,
    announce,
    digest_for,
    download,
    held_to_producer,
    kept,
    member_of,
    place,
    verified,
)

#: Where every Git LFS release publishes its archives and its checksums file.
RELEASES = "https://github.com/git-lfs/git-lfs/releases/download"

#: The checksums file every release publishes: one `<sha256> *<archive>` a line,
#: clear-signed, which leaves those lines as they are.
CHECKSUMS = "sha256sums.asc"

#: The held release's SHA-256 values, copied from the checksums file it
#: publishes, for the archive of each supported platform. The producer's own
#: archive of a release listed here is held to these and its verified copy is
#: kept between runs; one of any other release is held to its checksums file.
#:
#: Read the digests for a new release with:
#:
#:     curl -fsSL https://github.com/git-lfs/git-lfs/releases/download/v<version>/sha256sums.asc
DIGESTS: dict[str, dict[str, str]] = {
    "3.8.1": {
        "linux-amd64": "e72cf723a4a660438862282e8aecf3885fc8123e88bfcad534cf6b941a354b75",
        "linux-arm64": "67895dd77b63329796bc5efdd47b57f218e1f7b98717ebaf936a8238dbcaec0f",
        "darwin-arm64": "0ba10e897e0496412cd86eacaed4ed554c97ddc29bc5c709d28faa5eaaa2222c",
        "windows-amd64": "5bb771c12b3dacc535e912d0270a010c209d4da2e63819c5918e3547c2defed9",
        "windows-arm64": "7e70990e339efab3e793affb919355b548c9a41c5b6bb52d90267bcb84ba4784",
    }
}

#: The processor names a host reports, as the release names its archives.
ARCHITECTURES = {"x86_64": "amd64", "amd64": "amd64", "aarch64": "arm64", "arm64": "arm64"}

#: The operating systems the release builds for, as it names them.
SYSTEMS = {"linux": "linux", "darwin": "darwin", "win32": "windows"}


@dataclass(frozen=True, slots=True)
class Archive:
    """The one archive of a release built for this host."""

    #: The release, without its leading `v`.
    version: str
    #: The operating system as the release names it: `linux`, `darwin` or `windows`.
    system: str
    #: The processor as the release names it: `amd64` or `arm64`.
    architecture: str

    @property
    def name(self) -> str:
        """The archive's file name, as the checksums file lists it."""
        extension = "tar.gz" if self.system == "linux" else "zip"
        return f"git-lfs-{self.system}-{self.architecture}-v{self.version}.{extension}"

    @property
    def program(self) -> str:
        """The program's own file name on this system."""
        return "git-lfs.exe" if self.system == "windows" else "git-lfs"

    @property
    def member(self) -> str:
        """Where in the archive the program is."""
        return f"git-lfs-{self.version}/{self.program}"

    @property
    def pinned(self) -> Pinned | None:
        """The archive as the producer serves it, or none where no digest is committed."""
        host = f"{self.system}-{self.architecture}"
        digest = DIGESTS.get(self.version, {}).get(host)
        if digest is None:
            return None
        return Pinned(
            url=f"{RELEASES}/v{self.version}/{self.name}",
            name=self.name,
            sha256=digest,
            source=f"the digest this repository commits for {host}",
        )


def archive_for(version: str, system: str, machine: str) -> Archive:
    """The archive of `version` built for one host.

    Raises:
        InstallerError: If `version` is not a release, or the host is not one
            this installer knows.
    """
    if not RELEASE.fullmatch(version):
        msg = f"`{version}` is not a release: name one as `3.8.1`"
        raise InstallerError(msg)
    architecture = ARCHITECTURES.get(machine.lower())
    named = SYSTEMS.get(system)
    if named is None or architecture is None:
        msg = (
            f"this installer takes git-lfs for Linux, macOS and Windows on x86_64 or arm64, "
            f"and this host is {system} on {machine}. Install git-lfs {version} from "
            f"https://github.com/git-lfs/git-lfs/releases/tag/v{version} yourself."
        )
        raise InstallerError(msg)
    return Archive(version, named, architecture)


def install(archive: Archive, into: Path, *, releases: str = RELEASES) -> Path:
    """Download, verify and install one archive's `git-lfs` into a directory.

    Nothing is written into `into` until the archive has matched its digest:
    the committed one, for the producer's archive of a release `DIGESTS` lists,
    and otherwise the one the release's own checksums file lists for it.

    Raises:
        InstallerError: If a download fails, the digests disagree, or the
            archive carries no program.
    """
    held_to_producer(releases, RELEASES)
    pinned = archive.pinned if releases == RELEASES else None
    payload = kept(pinned) if pinned is not None else _listed(archive, releases)
    program = member_of(payload, name=archive.name, member=archive.member)
    return place(program, into, archive.program)


def _listed(archive: Archive, releases: str) -> bytes:
    """The archive `releases` serves, held to the checksums file served beside it.

    Raises:
        InstallerError: If a download fails, the file lists no digest for the
            archive, or the digests disagree.
    """
    base = f"{releases}/v{archive.version}"
    # llmlint: ignore[async_typed_clients_at_boundaries] suppressions.toml has the reason.
    checksums = download(f"{base}/{CHECKSUMS}").decode("utf-8", errors="replace")
    expected = digest_for(checksums, archive.name)
    if expected is None:
        msg = f"the release's {CHECKSUMS} lists no checksum for {archive.name}"
        raise InstallerError(msg)
    # llmlint: ignore[async_typed_clients_at_boundaries] suppressions.toml has the reason.
    return verified(
        f"{base}/{archive.name}",
        name=archive.name,
        expected=expected,
        source=f"the release's {CHECKSUMS}",
    )


def install_git_lfs(version: str, into: Path | None = None, *, releases: str = RELEASES) -> int:
    """Install git-lfs `version` for this host into `into`, `~/.local/bin` by default.

    Says what it installed and where, says so when that directory is not on
    PATH, and exits non-zero naming why when it installed nothing.
    """
    destination = into if into is not None else Path.home() / ".local" / "bin"
    try:
        held_to_producer(releases, RELEASES)
        archive = archive_for(version, sys.platform, platform.machine())
        installed = install(archive, destination, releases=releases)
    except InstallerError as refused:
        print(f"install-git-lfs: {refused}", file=sys.stderr)
        return 1
    return announce("install-git-lfs", f"git-lfs {version}", installed, destination, "git-lfs")
