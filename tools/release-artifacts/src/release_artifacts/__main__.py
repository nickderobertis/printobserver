"""Build one artifact this repository publishes, or every one of them."""

from __future__ import annotations

import argparse
import json
import math
import os
import sys
from pathlib import Path

from repo_checks.model import Repo
from repo_checks.verified_download import InstallerError

from release_artifacts import built, pinned_files, reused, tracking
from release_artifacts.arming import ArmingError, arm
from release_artifacts.build import BuildError, build, build_all, finished_program, staged_release
from release_artifacts.built import LAUNCHCTL_TIMEOUT_SECONDS
from release_artifacts.installing import InstallError, prove
from release_artifacts.publishing import PublishError, publish
from release_artifacts.registries import (
    RELEASED_FIELD,
    UNREADABLE,
    VERSION_FIELD,
    RegistryError,
    cut_at,
    dispatched,
    recorded,
    released_by,
    supported_version,
)
from release_artifacts.registries import prove as prove_registry
from release_artifacts.standin import Registries, StandinError
from release_artifacts.targets import TargetError, declared, workspace
from release_artifacts.tracking import TrackingError
from release_artifacts.world import World, WorldError, scripted_printer


def main(argv: list[str] | None = None) -> int:
    """Run one of this tool's commands, answering a process exit status."""
    parser = argparse.ArgumentParser(prog="release-artifacts", description=__doc__)
    parser.add_argument(
        "command",
        choices=[
            "build",
            "build-all",
            "stage-release",
            "prove",
            "prove-built",
            "prove-service",
            "publish",
            "world",
            "release-program",
            "release-program-key",
            "pinned-files",
            "pinned-files-key",
            "standin",
            "released",
            "answered",
            "arm-release-pr",
            "release-broken",
            "release-mended",
            "dispatched",
            "recorded",
            "list",
        ],
    )
    parser.add_argument("--target", default="", help="which declared target to build")
    parser.add_argument(
        "--registry",
        action="store_true",
        help="prove what the target's own registry serves, rather than a local build",
    )
    parser.add_argument(
        "--serves",
        action="append",
        default=[],
        metavar="VERSION",
        help="a version the stand-in registries serve, whose program runs and reports it",
    )
    parser.add_argument(
        "--broken",
        action="append",
        default=[],
        metavar="VERSION",
        help="a version they serve whose program installs and does not run",
    )
    parser.add_argument(
        "--mislabelled",
        action="append",
        default=[],
        metavar="SERVED=REPORTED",
        help="a version they serve whose program reports a different one",
    )
    parser.add_argument(
        "--release",
        action="append",
        default=[],
        metavar="TAG",
        help="a release the stand-in forge lists, whether or not anything serves it",
    )
    parser.add_argument(
        "--clients",
        type=Path,
        default=None,
        metavar="SUPERVISOR",
        help=(
            "serve the three clients from the stand-in registries, at the workspace's own "
            "version, with a release at that version whose asset carries SUPERVISOR — the "
            "real program a client's smoke check runs against"
        ),
    )
    parser.add_argument(
        "--octoprint",
        action="store_true",
        help="drive the OctoPrint `just octoprint-up` started, rather than a stand-in",
    )
    parser.add_argument(
        "--refusing",
        action="store_true",
        help="grant the operator nothing, so the policy refuses every action it is asked",
    )
    parser.add_argument(
        "--commit",
        default="",
        metavar="SHA",
        help="the commit a release-time run ran at, whose release is the one to prove",
    )
    parser.add_argument(
        "--answer",
        type=Path,
        default=None,
        metavar="PATH",
        help=(
            "what `release-plz release --output json` (or, for arm-release-pr, "
            "`release-plz release-pr --output json`) answered, as the file it was written to"
        ),
    )
    parser.add_argument(
        "--tag",
        default="",
        metavar="TAG",
        help="the existing release tag a hand-dispatched run builds and publishes",
    )
    parser.add_argument(
        "--record",
        type=Path,
        default=None,
        metavar="PATH",
        help="the record of which version a dispatched run published, written or read",
    )
    parser.add_argument(
        "--ref",
        default="",
        metavar="REF",
        help="the ref a hand-dispatched run was started on, as the forge names it",
    )
    parser.add_argument(
        "--run-url",
        default="",
        metavar="URL",
        help="the release workflow run release-broken or release-mended reports",
    )
    parser.add_argument(
        "--job",
        action="append",
        default=[],
        metavar="JOB=RESULT",
        help="a release workflow job and the result the forge reports it as",
    )
    parser.add_argument("--into", type=Path, default=Path("dist"))
    parser.add_argument(
        "--dist",
        type=Path,
        default=Path("dist"),
        help="what `build-all` wrote, which prove-built holds to the release contract and installs",
    )
    parser.add_argument("--root", type=Path, default=Path.cwd())
    parser.add_argument(
        "--service-root",
        type=Path,
        default=None,
        help="for prove-service: the directory the service is installed beneath, rather than /",
    )
    parser.add_argument(
        "--service-user",
        default=None,
        help="for prove-service: the user the installed service runs as",
    )
    parser.add_argument(
        "--service-timeout",
        type=_seconds,
        default=LAUNCHCTL_TIMEOUT_SECONDS,
        help="for prove-service: the seconds each launchctl command is given",
    )
    parser.add_argument(
        "--binary",
        type=Path,
        default=None,
        help="the printobserver program to carry, rather than building one",
    )
    arguments = parser.parse_args(argv)
    # Resolved here and nowhere else: everything below runs programs in
    # directories of its own, and a relative path handed to one of those would
    # name a different place in each.
    arguments.into = arguments.into.resolve()
    arguments.dist = arguments.dist.resolve()
    if arguments.binary is not None:
        arguments.binary = arguments.binary.resolve()
    repo = Repo(arguments.root)

    try:
        match arguments.command:
            case "list":
                for target in declared(repo.root):
                    print(f"{target.id}\t{target.description}")
            case "stage-release":
                staged = staged_release(repo, arguments.into, arguments.binary)
                print(f"staged {staged}", file=sys.stderr)
            case "world":
                return _world(repo, arguments)
            case "release-program":
                return _release_program(repo)
            case "release-program-key":
                print(f"{reused.KEY_FIELD}={reused.key(repo.root).value}")
            case "pinned-files":
                files = pinned_files.pinned_files(repo)
                fetched = pinned_files.keep(files)
                print(f"pinned files: {len(files)} kept, {fetched} downloaded", file=sys.stderr)
            case "pinned-files-key":
                print(f"{reused.KEY_FIELD}={pinned_files.key(pinned_files.pinned_files(repo))}")
            case "standin":
                return _standin(repo, arguments)
            case "released":
                return _released(repo, arguments)
            case "answered":
                return _answered(arguments)
            case "arm-release-pr":
                return _arm_release_pr(repo, arguments)
            case "release-broken" | "release-mended":
                return _tracked(arguments)
            case "dispatched":
                return _dispatched(repo, arguments)
            case "recorded":
                return _recorded(arguments)
            case "publish":
                return _publish(repo, arguments)
            case "prove":
                return _prove(repo, arguments)
            case "prove-built":
                return _prove_built(repo, arguments)
            case "prove-service":
                return _prove_service(repo, arguments)
            case "build-all":
                for built in build_all(repo, arguments.into, arguments.binary):
                    for path in built.paths:
                        print(f"{built.target}\t{path}")
            case _:
                return _build(repo, arguments)
    except (
        ArmingError,
        BuildError,
        InstallError,
        InstallerError,
        PublishError,
        RegistryError,
        StandinError,
        TargetError,
        TrackingError,
        WorldError,
    ) as refused:
        print(f"release-artifacts: {refused}", file=sys.stderr)
        return 1
    return 0


def _publish(repo: Repo, arguments: argparse.Namespace) -> int:
    """Publish what was built, saying what happened to each artifact.

    Every line the run said goes to standard output whether or not it failed —
    a reader of a failed publish needs to know what DID land as much as what
    did not — and the refusals go to standard error beside every other
    diagnostic, with the exit saying which it was.
    """
    try:
        said = publish(repo, arguments.into, dict(os.environ))
    except PublishError as refused:
        for line in refused.said:
            print(line)
        print(f"release-artifacts: {refused}", file=sys.stderr)
        return 1
    for line in said:
        print(line)
    return 0


def _prove(repo: Repo, arguments: argparse.Namespace) -> int:
    """Prove one artifact: what this tree built, or what its registry serves.

    A proof's own answer is the exit status, and the report goes wherever a
    reader of that answer looks: a pass to standard output, and the two
    failures to standard error beside every other diagnostic this program
    writes.
    """
    if not arguments.target:
        print("prove takes --target <id>; `list` names them", file=sys.stderr)
        return 2
    if arguments.registry:
        try:
            proof = prove_registry(repo, arguments.target, arguments.into, dict(os.environ))
        except RegistryError as unreadable:
            # An exit of its own, and not one of the three outcomes: a registry
            # nothing could read is a network rather than a release or a build.
            print(f"release-artifacts: {unreadable}", file=sys.stderr)
            return UNREADABLE
        print(proof.report, file=sys.stdout if proof.exit_status == 0 else sys.stderr)
        return proof.exit_status
    print(prove(repo, arguments.target, arguments.into, arguments.binary))
    return 0


def _seconds(given: str) -> float:
    """A duration in seconds: finite and above zero, or a usage error naming what was given.

    Raises:
        argparse.ArgumentTypeError: If `given` is no such number.
    """
    try:
        seconds = float(given)
    except ValueError as unreadable:
        msg = f"{given!r} is not a number of seconds"
        raise argparse.ArgumentTypeError(msg) from unreadable
    if not math.isfinite(seconds) or seconds <= 0:
        msg = f"{given!r} is not a finite number of seconds above zero"
        raise argparse.ArgumentTypeError(msg)
    return seconds


def _prove_built(repo: Repo, arguments: argparse.Namespace) -> int:
    """Prove what `build-all` wrote, before it is published: its contract, then each install.

    The program is `--binary`, or the release build `build-all` already left
    where none is named; nothing is compiled. A proof that passed is one line.
    """
    binary = arguments.binary or finished_program(repo)
    print(
        f"prove-built: {'; '.join(built.prove_built(repo, arguments.dist, arguments.into, binary))}"
    )
    return 0


def _prove_service(repo: Repo, arguments: argparse.Namespace) -> int:
    """Install the built program as the launchd service, load it, read it back, unload it.

    `--service-root` and `--service-user` are the installer's own `--root` and
    `--user`, for a machine that is not this host's `/`.
    """
    said = built.prove_service(
        repo,
        arguments.binary or finished_program(repo),
        root=arguments.service_root,
        user=arguments.service_user,
        timeout=arguments.service_timeout,
    )
    print(f"prove-service: {'; '.join(said)}")
    return 0


def _released(repo: Repo, arguments: argparse.Namespace) -> int:
    """Say which release the release-time run at one commit cut.

    Answered as `version=<version>`, which is the one line a job publishes an
    output from: the release-time run resolves this once and hands that one
    concrete version to every route proof, so the three cannot resolve three
    different releases between them.

    A run that cut no release answers an empty field rather than failing, which
    is every push that found nothing unreleased — and what the jobs proving a
    route are gated on, so an ordinary push proves nothing rather than proving
    somebody else's release.
    """
    if not arguments.commit:
        print(
            "released takes --commit <sha>: the commit a release-time run ran at",
            file=sys.stderr,
        )
        return 2
    print(f"{VERSION_FIELD}={cut_at(repo.root, arguments.commit)}")
    return 0


def _answered(arguments: argparse.Namespace) -> int:
    """Say what the publishing job released, read off the release program's own answer.

    Answered as `released=<tag> <tag>...`, the one line a job publishes an
    output from, and `released=` where the program released nothing. The
    artifact build and the artifact publish are gated on that field rather
    than on the program's exit status, because it exits zero having released
    nothing — every ordinary push, under `release_always` — and the registries
    refuse a version they already serve.
    """
    if arguments.answer is None:
        print(
            "answered takes --answer <path>: the file `release-plz release --output json` "
            "wrote its answer to",
            file=sys.stderr,
        )
        return 2
    if not arguments.answer.is_file():
        msg = (
            f"{arguments.answer} is not there, so nothing says what the release program "
            f"released: it is what `release-plz release --output json` was told to write"
        )
        raise RegistryError(msg)
    try:
        answer = arguments.answer.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as unreadable:
        msg = f"{arguments.answer} could not be read as the release program's answer: {unreadable}"
        raise RegistryError(msg) from unreadable
    tags = released_by(answer)
    print(f"{RELEASED_FIELD}={' '.join(tags)}")
    return 0


def _arm_release_pr(repo: Repo, arguments: argparse.Namespace) -> int:
    """Arm auto-merge on the release pull request the drafting step just answered.

    Only the pull request the program's own answer names is touched; an answer
    naming none arms nothing and says so. A refusal fails the step, naming the
    pull request and the forge's words, rather than leaving the release blocked
    in silence.
    """
    if arguments.answer is None:
        print(
            "arm-release-pr takes --answer <path>: the file `release-plz release-pr "
            "--output json` wrote its answer to",
            file=sys.stderr,
        )
        return 2
    print("; ".join(arm(arguments.answer, repo)))
    return 0


def _tracked(arguments: argparse.Namespace) -> int:
    """Open, comment on or close the one issue saying the release path on `main` is broken.

    `release-broken` is handed every job's result and says which failed;
    `release-mended` closes the open issue. Both name the run.

    Exits 0 having told the forge; 2 where what it was handed is not a run
    address, or not jobs and results of which one failed — a step written
    wrongly, which nothing on the forge would mend; and 1 where the forge could
    not be told or the environment is not the one the forge hands a step.
    """
    try:
        if not arguments.run_url:
            msg = f"{arguments.command} takes --run-url <url>: the release workflow run it reports"
            raise tracking.TrackingError(msg)
        run = tracking.run_url(arguments.run_url)
        results = tracking.outcomes(arguments.job)
        if (
            arguments.command == "release-broken"
            and tracking.Outcome.FAILURE not in results.values()
        ):
            msg = f"no job handed failed ({results}), so there is nothing to report"
            raise tracking.TrackingError(msg)
    except tracking.TrackingError as misused:
        print(f"release-artifacts: {misused}", file=sys.stderr)
        return 2
    forge = tracking.forge(os.environ)
    if arguments.command == "release-broken":
        print(tracking.broken(forge, run, results))
    else:
        print(tracking.mended(forge, run))
    return 0


def _dispatched(repo: Repo, arguments: argparse.Namespace) -> int:
    """Say which release a hand-dispatched run publishes, and record the version it names.

    Answered as `released=<tag>`, the same line `answered` prints for a cut
    release, so the jobs gated on that field read a dispatch and a push alike.
    The record holds the one `version=<version>` line `released` prints, and is
    what crosses to the install-path proof. Nothing is printed and nothing is
    written for a tag that is refused: the job fails, and the jobs after it
    are skipped rather than handed a tag nothing verified.
    """
    if not arguments.tag:
        print("dispatched takes --tag <tag>: the existing release tag to publish", file=sys.stderr)
        return 2
    if arguments.record is None:
        print(
            "dispatched takes --record <path>: where to write the version it names",
            file=sys.stderr,
        )
        return 2
    if not arguments.ref:
        print("dispatched takes --ref <ref>: the ref the run was started on", file=sys.stderr)
        return 2
    version = dispatched(repo.root, arguments.tag, arguments.ref, _base_branch(repo))
    arguments.record.parent.mkdir(parents=True, exist_ok=True)
    arguments.record.write_text(f"{VERSION_FIELD}={version}\n", encoding="utf-8")
    print(f"{RELEASED_FIELD}={arguments.tag.strip()}")
    return 0


def _base_branch(repo: Repo) -> str:
    """The branch a dispatched publish is made on, as `repo-policy.toml` declares it.

    Raises:
        RegistryError: If the checkout declares none, which is a checkout of
            something other than this repository.
    """
    try:
        declared = repo.policy.get("repository", {}).get("base_branch", "")
    except OSError as unreadable:
        msg = f"{repo.root} carries no readable `repo-policy.toml`: {unreadable}"
        raise RegistryError(msg) from unreadable
    if not isinstance(declared, str) or not declared.strip():
        msg = (
            f"{repo.root}'s `repo-policy.toml` declares no `repository.base_branch`, so "
            f"nothing says which ref a dispatched publish is made on"
        )
        raise RegistryError(msg)
    return declared.strip()


def _recorded(arguments: argparse.Namespace) -> int:
    """Say which version a dispatched run recorded, as `version=<version>`.

    The one line the install-path proof's resolving job publishes its output
    from after a dispatched run, exactly as `released` answers it after a push.
    A record it cannot read is refused rather than answered as an empty field:
    the route proofs skip on that field, and a proof skipped over an unreadable
    record is a publish nobody checked.
    """
    if arguments.record is None:
        print(
            "recorded takes --record <path>: the record a dispatched run wrote",
            file=sys.stderr,
        )
        return 2
    print(f"{VERSION_FIELD}={recorded(arguments.record)}")
    return 0


def _build(repo: Repo, arguments: argparse.Namespace) -> int:
    """Build one declared target, and say where each file it wrote went."""
    if not arguments.target:
        print("build takes --target <id>; `list` names them", file=sys.stderr)
        return 2
    built = build(repo, arguments.target, arguments.into, arguments.binary)
    for path in built.paths:
        print(f"{built.target}\t{path}")
    return 0


def _version(given: str, *, option: str) -> str:
    """One version a caller named, as the registries serve it.

    What a version is, is `registries.supported`'s answer rather than a second
    pattern here: a stand-in that served a version the proof reading it could
    not select would be a stand-in for nothing.

    Raises:
        StandinError: If it is not a version release automation would have
            written. Everything a caller names here reaches a package
            manifest, a wheel's own file name and a path on disk, so it is
            validated where it arrives rather than where it lands.
    """
    version = supported_version(given)
    if not version:
        msg = (
            f"`{option} {given}` is not a version to serve: it must be three numbers, "
            f"as `0.1.0` or `v0.1.0`"
        )
        raise StandinError(msg)
    return version


def _mislabelled(given: str) -> tuple[str, str]:
    """The version a package is served as, and the one its program reports.

    Raises:
        StandinError: If either side is missing or is not a version.
    """
    served, separator, reported = given.partition("=")
    if not separator:
        msg = f"`--mislabelled {given}` names no reported version: write it as `0.1.0=0.2.0`"
        raise StandinError(msg)
    return _version(served, option="--mislabelled"), _version(reported, option="--mislabelled")


def _standin(repo: Repo, arguments: argparse.Namespace) -> int:
    """Stand every registry up, say where they answer, and hold them up.

    One implementation, two consumers: this repository's own suites drive the
    registry proof against these, and a developer runs the same proof against
    them by hand. Held up until whoever started it closes this program's input,
    which is what a journey does when it is done — and what the operating system
    does for it if that journey is killed.
    """
    serving = [_version(str(version), option="--serves") for version in arguments.serves]
    broken = [_version(str(version), option="--broken") for version in arguments.broken]
    mislabelled = [_mislabelled(str(pair)) for pair in arguments.mislabelled]
    released = [_version(str(tag), option="--release") for tag in arguments.release]

    registries = Registries(repo, arguments.into)
    try:
        for version in serving:
            registries.serve(version)
        for version in broken:
            registries.serve(version, broken=True)
        for served, reported in mislabelled:
            registries.serve(served, reported=reported)
        for tag in released:
            registries.release(f"v{tag}")
        if arguments.clients is not None:
            # The clients are built at the workspace's own version, so the
            # release their supervisor is taken from is listed at that version
            # too, carrying the caller's program rather than the stand-in's.
            registries.serve(
                workspace(repo.root)["version"], program=_supervisor(arguments.clients)
            )
            registries.serve_clients()
        print(json.dumps({"base": registries.base}), flush=True)
        sys.stdin.read()
    finally:
        registries.stop()
    return 0


def _supervisor(given: Path) -> Path:
    """The program a stand-in release is to carry, checked to be one.

    Raises:
        StandinError: If it is not a file: a release carrying nothing would
            leave every client proof reporting the release rather than the
            client.
    """
    if not given.is_file():
        msg = f"`--clients` names {given}, which is not a program a release can carry"
        raise StandinError(msg)
    return given


def _release_program(repo: Repo) -> int:
    """Prepare the release program the worlds carry, and say in one line how and where.

    `reused <path>` or `built <path>`: the path's own directory is the key it
    is kept under, so the line names that too.
    """
    made = reused.prepared(repo)
    print(f"{'reused' if made.reused else 'built'} {made.path}")
    return 0


def _world(repo: Repo, arguments: argparse.Namespace) -> int:
    """Bring a supervisor up, say where it is, and hold it up until stdin closes.

    One implementation, three consumers: each client's own printer-integration
    journey spawns this, reads the one line it prints, drives its nine steps
    against that supervisor, and closes this program's input to bring it down.
    A world stood up three times in three languages would be three worlds.
    """
    from release_artifacts.build import program

    printer = scripted_printer(repo.root) if arguments.octoprint else None
    carried = (
        program(repo, arguments.binary)
        if arguments.binary is not None
        else reused.prepared(repo).path
    )
    world = World(carried, arguments.into, printer, refusing=arguments.refusing)
    try:
        running = world.start()
        print(
            json.dumps(
                {
                    "server": running.server,
                    "credential": running.credential,
                    "print_id": running.print_id,
                    "image_id": running.image_id,
                    "event_id": running.event_id,
                    "spool_id": running.spool_id,
                    "state": str(running.state),
                    "file_name": running.file_name,
                    "read_at": running.read_at,
                }
            ),
            flush=True,
        )
        # Held up until whoever started it closes this program's input, which
        # is what a journey does when it is done — and what the operating
        # system does for it if that journey is killed.
        sys.stdin.read()
    finally:
        world.stop()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
