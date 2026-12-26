"""One verified download, shared by every installer that puts a held release on PATH.

`repo-policy.toml` holds three programs at an exact release — GitHub CLI, the
release program and PowerShell — and no package manager installs an exact
release of any of them on every host this repository supports. Each is taken
from the release's own published artifact instead, and none of them reaches a
path until the bytes that were downloaded hash to a SHA-256 somebody can check:
one the release itself publishes, or one this repository commits.

That sequence — refuse an address nothing vouches for, download, hash, compare,
unpack, place — is the same for all three, so it is written here once. What an
installer states is what its release calls its artifacts and where the digest
comes from; nothing about downloading one.
"""

from __future__ import annotations

import hashlib
import io
import os
import ssl
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
import zlib
from dataclasses import dataclass
from http.client import HTTPException, HTTPMessage, InvalidURL
from pathlib import Path
from typing import IO

#: Seconds urllib waits on any one blocking socket operation — the connection
#: or a single read — rather than a bound on the whole download: a slow
#: release that is still arriving finishes, and a server that stops answering
#: is refused.
DOWNLOAD_TIMEOUT = 120

#: Seconds waited before each further attempt at a download that failed in a way
#: the next one may not, so there is one more attempt than there are waits. The
#: forge answers a moment's overload with a 503, which a gate must outlast.
RETRY_WAITS: tuple[float, ...] = (2, 5, 15)

#: The hosts an installer may download from over plain HTTP: the loopback
#: addresses a suite serves an installer its own stand-in release on, and no
#: name that a resolver decides.
LOOPBACK = frozenset({"127.0.0.1", "::1"})

#: The host permitted for an initial HTTPS release address. Redirects from it
#: may reach other TLS hosts through `followed`. `https` alone is insufficient
#: for the initial address: gh and PowerShell read a checksums file beside the
#: archive, so an arbitrary origin could serve both bytes and their approval.
#: `test_verified_download.py` holds each installer's own address to it.
FORGE = "github.com"

#: Where a verified copy of each pinned file is kept between runs, in the
#: recipes' own scratch space, which git ignores. Continuous integration keeps
#: this directory in its cache under `just pinned-files-key`.
KEPT = Path(__file__).resolve().parents[4] / ".just-tmp" / "pinned-files"


#: `platform.machine()` spells one processor differently per host — Linux
#: `x86_64` and `aarch64`, macOS `arm64`, Windows `AMD64` and `ARM64` — and is
#: read lowercased, so this maps every spelling it knows to one name. The
#: PowerShell and release program installers read a host through it; gh's names
#: its archives by the producer's own spelling, which is its own map.
ARCHITECTURES = {
    "x86_64": "x86_64",
    "amd64": "x86_64",
    "x64": "x86_64",
    "aarch64": "aarch64",
    "arm64": "aarch64",
}


class InstallerError(Exception):
    """Why a held release could not be installed, in words a caller acts on."""


def permitted(url: str) -> bool:
    """Whether an installer downloads from this address at all.

    The producer's forge over TLS, and a loopback address over plain HTTP, which
    is how a suite serves an installer a stand-in release. `--releases` is a
    caller's input, so this is what keeps one of these installers from being an
    arbitrary downloader — and the host matters as much as the scheme, because
    two of the three installers read the digest that vouches for an archive out
    of a file served beside it. Any `https` host would therefore be a host free
    to hand an installer bytes and its own approval of them together.

    The address is **parsed** rather than read off the front, because everything
    before an `@` in an authority is userinfo: `http://127.0.0.1:80@example.com`
    begins with a loopback address, names `example.com` as its host, and would
    pass any check made on the text.

    An authority the parser itself refuses — `https://[::1`, whose IPv6 bracket
    never closes, or `https://github.com:bad`, whose port is no number — is not
    an address either, and is answered here rather than let out as a
    `ValueError` from under a caller who passed `--releases` and is owed a
    refusal naming what they passed. The port is read for that alone: which
    port the forge is reached on is the forge's business.
    """
    try:
        parsed = urllib.parse.urlsplit(url)
        hostname = parsed.hostname
        _ = parsed.port
    except ValueError:
        return False
    if parsed.scheme == "https":
        return hostname == FORGE
    return parsed.scheme == "http" and hostname in LOOPBACK


def held_to_producer(releases: str, producer: str) -> None:
    """Refuse a release address that is neither the producer's own nor a loopback stand-in.

    `permitted` holds every download to the forge, and that is not enough for
    the address a caller hands an installer as `--releases`: any repository on
    the forge publishes releases, and gh's and PowerShell's installers read the
    digest vouching for an archive out of the same release as the archive. So a
    `--releases` naming somebody else's repository would name a release free to
    serve bytes and its own approval of them. What a caller may name instead of
    the producer's own address is a suite's stand-in on loopback, and only that.

    Raises:
        InstallerError: If `releases` is neither.
    """
    if releases == producer:
        return
    if permitted(releases) and urllib.parse.urlsplit(releases).scheme == "http":
        return
    msg = (
        f"{releases} is not an address this installer downloads from: it takes {producer}, "
        f"or a stand-in release served on loopback"
    )
    raise InstallerError(msg)


def followed(url: str, *, from_url: str) -> bool:
    """Whether a redirect an answer names is one an installer follows.

    A release asset on the forge is answered with a redirect to the forge's own
    asset store, so following one is how any of these downloads completes and
    the host cannot be held to `FORGE` here. A TLS answer may redirect only to
    TLS. A loopback HTTP stand-in may redirect to another loopback HTTP address
    so its release journey can exercise redirects over real sockets. An address
    whose authority the parser refuses, its port included, is followed nowhere.
    """
    try:
        parsed = urllib.parse.urlsplit(url)
        hostname = parsed.hostname
        _ = parsed.port
        origin = urllib.parse.urlsplit(from_url)
        origin_host = origin.hostname
        _ = origin.port
    except ValueError:
        return False
    if parsed.scheme == "https":
        return True
    return (
        parsed.scheme == "http"
        and hostname in LOOPBACK
        and origin.scheme == "http"
        and origin_host in LOOPBACK
    )


class _Redirects(urllib.request.HTTPRedirectHandler):
    """Follow a redirect only where `followed` admits the address it names."""

    def redirect_request(
        self,
        req: urllib.request.Request,
        fp: IO[bytes],
        code: int,
        msg: str,
        headers: HTTPMessage,
        newurl: str,
    ) -> urllib.request.Request | None:
        """Refuse the redirect outright rather than hand urllib another address."""
        if not followed(newurl, from_url=req.full_url):
            reason = f"redirected to {newurl}, which is not an address this installer follows"
            raise urllib.error.HTTPError(newurl, code, reason, headers, None)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def transient(error: Exception) -> bool:
    """Whether a failed download may succeed if it is simply asked for again.

    A 5xx is the server's own trouble, and a connection that was refused,
    dropped or cut short is the network's. Any other status is an answer about
    the address, a refused redirect among them, and a certificate that does not
    verify or an address no request can be written for is the same every time.
    """
    if isinstance(error, urllib.error.HTTPError):
        return error.code >= 500
    reason = error.reason if isinstance(error, urllib.error.URLError) else error
    if isinstance(reason, (ssl.SSLCertVerificationError, InvalidURL)):
        return False
    return isinstance(reason, (OSError, HTTPException))


def download(url: str) -> bytes:
    """One file of a release, or why it could not be fetched.

    Every redirect the answer names is held to `followed` before it is taken,
    so a download that began at the forge over TLS cannot be walked off it onto
    plain HTTP by whatever answered.

    A `transient` failure is asked again after each of `RETRY_WAITS`, from the
    address first named; any other fails at once.

    Raises:
        InstallerError: If the address is not one an installer downloads from,
            a redirect names one it does not follow, or the download fails.
    """
    if not permitted(url):
        msg = f"{url} is not an address this installer downloads from"
        raise InstallerError(msg)
    opener = urllib.request.build_opener(_Redirects)
    waits = iter(RETRY_WAITS)
    while True:
        try:
            # llmlint: ignore[async_typed_clients_at_boundaries] suppressions.toml has the reason.
            with opener.open(url, timeout=DOWNLOAD_TIMEOUT) as answer:
                return answer.read()
        except (urllib.error.URLError, OSError, HTTPException) as error:
            wait = next(waits, None) if transient(error) else None
            if wait is None:
                msg = f"{url} could not be downloaded: {error}"
                raise InstallerError(msg) from error
            print(f"{url} failed ({error}); trying again in {wait:g} s", file=sys.stderr)
        time.sleep(wait)


def verified(url: str, *, name: str, expected: str, source: str) -> bytes:
    """Download one artifact and answer its bytes only if they hash to `expected`.

    `name` is what the artifact is called and `source` is what states the digest
    — the release's own checksums file, or this repository's committed one — so
    that a refusal names both halves of the comparison a reader has to make.

    Raises:
        InstallerError: If the download fails, or the digests disagree.
    """
    payload = download(url)
    actual = hashlib.sha256(payload).hexdigest()
    if actual != expected:
        msg = f"{name} hashes to {actual}, and {source} lists {expected}: nothing was installed"
        raise InstallerError(msg)
    return payload


@dataclass(frozen=True, slots=True)
class Pinned:
    """One file of the forge whose address and digest this repository both commits."""

    #: Where the forge serves it.
    url: str
    #: What it is called, in a refusal.
    name: str
    #: The committed SHA-256 its bytes hash to.
    sha256: str
    #: What states that digest, in a refusal.
    source: str

    @property
    def file(self) -> str:
        """The name its copy is kept under: a moved pin is another file."""
        return f"{self.sha256}-{self.name.rsplit('/', 1)[-1]}"


def held(pinned: Pinned, *, into: Path = KEPT) -> bytes | None:
    """A pinned file's bytes from its kept copy, or none where no copy hashes to its digest."""
    copy = into / pinned.file
    if not copy.is_file():
        return None
    payload = copy.read_bytes()
    return payload if hashlib.sha256(payload).hexdigest() == pinned.sha256 else None


def kept(pinned: Pinned, *, into: Path = KEPT) -> bytes:
    """A pinned file's verified bytes: the copy kept in `into`, or a download kept there.

    A pinned file never changes, so a copy that hashes to its digest is read and
    the forge is asked nothing. One that is missing, or hashes to anything else,
    is downloaded, verified and kept over it, whole or not at all.

    Raises:
        InstallerError: If the download fails, or the digests disagree.
    """
    copy = held(pinned, into=into)
    if copy is not None:
        return copy
    payload = verified(pinned.url, name=pinned.name, expected=pinned.sha256, source=pinned.source)
    into.mkdir(parents=True, exist_ok=True)
    # A name of its own, because suites running beside each other keep one file.
    with tempfile.NamedTemporaryFile(dir=into, delete=False) as staged:
        staged.write(payload)
    Path(staged.name).replace(into / pinned.file)
    return payload


def digest_for(listing: str, name: str) -> str | None:
    """The SHA-256 a checksums listing states for one file, or none if it states none.

    Both listings this repository reads are one file per line, the digest first
    and the name second: `gh`'s separates them with two spaces, and PowerShell's
    writes the name with the `*` a binary-mode digest carries. Reading them on
    whitespace takes either without a second reader.
    """
    for line in listing.splitlines():
        parts = line.strip().split()
        if len(parts) == 2 and len(parts[0]) == 64 and parts[1].lstrip("*") == name:
            return parts[0].lower()
    return None


def member_of(payload: bytes, *, name: str, member: str) -> bytes:
    """One file out of a verified archive, which is `.zip` or `.tar.gz` by its name.

    Raises:
        InstallerError: If the archive carries no such file, or cannot be read.
    """
    try:
        if name.endswith(".zip"):
            with zipfile.ZipFile(io.BytesIO(payload)) as bundle:
                return bundle.read(member)
        with tarfile.open(fileobj=io.BytesIO(payload), mode="r:gz") as bundle:
            extracted = bundle.extractfile(member)
            if extracted is None:
                raise KeyError(member)
            return extracted.read()
    except (KeyError, tarfile.TarError, zipfile.BadZipFile, zlib.error, EOFError) as error:
        msg = f"{name} carries no {member}: {error}"
        raise InstallerError(msg) from error


def unpack(payload: bytes, *, name: str, into: Path) -> None:
    """Every file of a verified `.tar.gz` into a directory of its own.

    A program that is a whole runtime rather than one file is unpacked whole.
    `filter="data"` is the extraction the interpreter vouches for: an entry
    naming a path outside `into`, a link leaving it, or a device is refused
    rather than written.

    Raises:
        InstallerError: If the archive cannot be read, or carries an entry the
            data filter refuses.
    """
    try:
        with tarfile.open(fileobj=io.BytesIO(payload), mode="r:gz") as bundle:
            bundle.extractall(into, filter="data")
    except (tarfile.TarError, zlib.error, EOFError, OSError) as error:
        msg = f"{name} could not be unpacked into {into}: {error}"
        raise InstallerError(msg) from error


def place(program: bytes, into: Path, name: str) -> Path:
    """Write one program into a directory and make it executable, atomically.

    It is staged beside its own name and moved onto it, so a caller that reaches
    for the program while this runs finds either the copy that was there or the
    whole new one, never a partial file.
    """
    target = into / name
    staged = into / f".{name}.part"
    try:
        into.mkdir(parents=True, exist_ok=True)
        staged.write_bytes(program)
        # Both operations act on the file just written in this directory. A
        # separate natural refusal needs an external filesystem change between
        # these calls; the write refusal is driven through the public verb.
        staged.chmod(0o755)
        staged.replace(target)
    except OSError as error:
        msg = (
            f"{name} could not be placed in {into}: {error}; the installed program was not replaced"
        )
        raise InstallerError(msg) from error
    return target


def announce(verb: str, installed: str, at: Path, destination: Path, program: str) -> int:
    """Say what a verb installed and where, and that its directory is off PATH if it is.

    A directory off PATH is an install that worked and a program nobody can
    run, so that is said rather than left to a `command not found` later.
    Answers the verb's exit status, which is success.
    """
    print(f"{verb}: installed {installed} at {at}", file=sys.stderr)
    if str(destination) not in os.environ.get("PATH", "").split(os.pathsep):
        print(
            f"{verb}: {destination} is not on PATH; put it there before running {program}",
            file=sys.stderr,
        )
    return 0
