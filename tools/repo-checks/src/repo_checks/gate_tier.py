"""Which projects one run of a gate tier reaches, and the one place that decides it.

Every recipe of `just check` that fans out over the project graph takes a tier:

* `affected`, the default, runs `nx affected` against an explicitly derived
  base commit — `NX_BASE` where the environment names one, and otherwise the
  merge base of `HEAD` with the base branch `repo-policy.toml` declares. Nx's
  own implicit default is not used, because it is not deterministic across a
  shallow checkout.
* `all` runs `nx run-many` over every project: the full sweep.

`affected` fails closed to the whole graph rather than to nothing. Where no
merge base can be derived there is no change to scope by, and where a change
touches a file no project owns — the justfile, `AGENTS.md`, a workflow,
`repo-policy.toml`, a script — the graph cannot say which suites read it, so
both run every project and say why. An `NX_BASE` that is neither a plain ref
name nor a commit SHA, or that names no commit, is refused rather than guessed
around: it came from outside, and a base nobody meant is a narrower run nobody
asked for.

The `test` target of an affected run reaching any crate runs over every project
that measures one. The Rust floor is the workspace's, one figure over every
crate, and `just coverage` can hold a run to it only where that run measured
every crate: a crate whose own figure is under the floor is carried by the
others in the sweep, so a run measuring it with its dependents alone would fail
over a change that lowered nothing.

A run may also be narrowed to one side of a project tag, named in
`PRINTOBSERVER_GATE_PROJECTS` as `<tag>` (the projects carrying it) or `!<tag>`
(the projects carrying none of it): every project the other side holds is
excluded from the Nx invocation, so the two sides of one tag together run
exactly what the unnarrowed run does, none of it twice. Continuous integration
runs its measured tiers that way (`just ci-measured`): the projects tagged
`platform:independent` once, in the `lint` job, and every other project in each
platform's `test` job. Several sides joined by `,` narrow to the projects on
every one of them, which is how `just ci-measured` measures one side's timing
budgets (`type:budget`) apart from the rest of that side.

Two verbs:

* `run TIER TARGET...` runs the targets over the tier's projects, saying first
  which projects that is and why;
* `select` answers `all` for the release pull request `release-plz` opens,
  `affected` for every other pull request and every push to the base branch,
  and `all` for a run nothing here recognises, off the event the forge started
  it with: what `just budgets-release-pr` tells the release pull request apart
  by.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path
from typing import TYPE_CHECKING

from repo_checks import e2e_session
from repo_checks.model import Repo
from repo_checks.shell import run

if TYPE_CHECKING:
    from repo_checks.checks_graph import Project


class Tier(StrEnum):
    """The two tiers a gate run is at: the projects a change reaches, or every one."""

    AFFECTED = "affected"
    ALL = "all"


AFFECTED = Tier.AFFECTED
ALL = Tier.ALL
TIERS = tuple(Tier)

#: The variables a caller names the base and head commits in. `nx-set-shas`
#: exports both, and Nx reads them itself too.
BASE_VARIABLE = "NX_BASE"
HEAD_VARIABLE = "NX_HEAD"

#: What a base may be: a commit SHA, abbreviated or whole, or a plain ref name —
#: letters, digits and `. _ / -`, starting with neither `-` nor `.` nor `/`, with
#: no `..` or `//` anywhere and no trailing `/` or `.lock`, which is the subset of
#: git's own ref-name rules a value interpolated nowhere but `git` and `nx` needs.
SHA = re.compile(r"^[0-9a-f]{7,64}$")
REF_NAME = re.compile(r"^(?![-./])(?!.*\.\.)(?!.*//)(?!.*/$)(?!.*\.lock$)[A-Za-z0-9._/-]+$")
#: An Nx target name as every `project.json` here spells one: letters, digits
#: and `- _ :`, starting with a letter, so nothing option-shaped reaches Nx.
TARGET_NAME = re.compile(r"^[A-Za-z][A-Za-z0-9_:-]*$")

#: The variable narrowing a run to one side of a project tag, and what it may hold.
PROJECTS_VARIABLE = "PRINTOBSERVER_GATE_PROJECTS"
TAG_FILTER = re.compile(r"^(?P<negated>!)?(?P<tag>[a-z][a-z0-9_-]*:[a-z0-9][a-z0-9_-]*)$")

#: The target recording coverage as it runs, and the command by which a project's
#: own is one that measures crates.
MEASURED_TARGET = "test"
MEASURES_CRATES = "cargo llvm-cov"

#: The exit a refused tier or base answers with, apart from the exit of an Nx
#: run, which is passed back as it is.
REFUSED = 2

#: Where `release-plz.toml` names the head-branch prefix of the release pull
#: request — the one statement of it, which `release-plz` and the selector both
#: read, so neither restates the other's default.
RELEASE_BRANCH_KEY = "pr_branch_prefix"

#: How many of the paths no project owns a run names before counting the rest.
NAMED_PATHS = 5


class TierError(ValueError):
    """A tier or a base this module refuses to run against."""


@dataclass(frozen=True, slots=True)
class Scope:
    """What one run of a tier reaches: a base to diff against, or the whole graph."""

    #: The base commit, as a SHA, or none where the run is over every project.
    base: str | None
    #: The head commit, where the caller named one; the working tree otherwise.
    head: str | None
    #: Why the run reaches what it reaches, as a reader is told it.
    reason: str

    def nx(self, *targets: str, exclude: Sequence[str] = ()) -> list[str]:
        """The `nx` invocation running `targets` over this scope, leaving `exclude` out."""
        left_out = [f"--exclude={','.join(exclude)}"] if exclude else []
        if self.base is None:
            return ["bunx", "nx", "run-many", "-t", *targets, *left_out]
        head = [f"--head={self.head}"] if self.head is not None else []
        return [
            "bunx",
            "nx",
            "affected",
            f"--base={self.base}",
            *head,
            "-t",
            *targets,
            *left_out,
        ]


@dataclass(frozen=True, slots=True)
class Side:
    """One side of a project tag: the projects carrying it, or those carrying none of it."""

    tag: str
    negated: bool

    def admits(self, tags: Iterable[str]) -> bool:
        """Whether a project carrying `tags` is on this side."""
        return (self.tag in tags) != self.negated

    def __str__(self) -> str:
        """As a caller names it."""
        return f"{'!' if self.negated else ''}{self.tag}"


@dataclass(frozen=True, slots=True)
class ProjectFilter:
    """Sides of project tags a run is narrowed to, a project admitted where every one admits it.

    One side alone is one tag's side, and `<tag>,!<other>` that side less the
    projects carrying the other.
    """

    sides: tuple[Side, ...]

    @classmethod
    def named(cls, named: str) -> ProjectFilter:
        """The sides a caller named, each as `<tag>` or `!<tag>`, joined by `,`.

        Raises:
            TierError: If one is neither, so no project could be told apart by it.
        """
        sides: list[Side] = []
        for side in named.split(","):
            found = TAG_FILTER.match(side)
            if found is None:
                msg = (
                    f"{PROJECTS_VARIABLE}={named!r} is not a project tag such as `lang:rust`, "
                    f"or one with `!` in front for the projects carrying none of it, "
                    f"or several of those joined by `,`"
                )
                raise TierError(msg)
            sides.append(Side(found["tag"], found["negated"] is not None))
        return cls(tuple(sides))

    def admits(self, tags: Iterable[str]) -> bool:
        """Whether a project carrying `tags` is on every side."""
        carried = set(tags)
        return all(side.admits(carried) for side in self.sides)

    def __str__(self) -> str:
        """As a caller names it."""
        return ",".join(str(side) for side in self.sides)


def project_filter(environ: Mapping[str, str] | None = None) -> ProjectFilter | None:
    """The sides of tags `PRINTOBSERVER_GATE_PROJECTS` narrows a run to, or none.

    Raises:
        TierError: If it names no tag `ProjectFilter.named` reads.
    """
    named = (os.environ if environ is None else environ).get(PROJECTS_VARIABLE, "")
    return ProjectFilter.named(named) if named else None


def excluded(repo: Repo, narrowed: ProjectFilter | None) -> list[str]:
    """Every project the other side of `narrowed` holds, by name, in name order.

    Raises:
        TierError: If a project file is not one the graph reader reads.
    """
    if narrowed is None:
        return []
    from repo_checks import checks_graph

    try:
        declared = checks_graph.projects(repo)
    except checks_graph.ProjectFileError as malformed:
        raise TierError(str(malformed)) from malformed
    return sorted(project.name for project in declared if not narrowed.admits(project.tags))


def command(
    repo: Repo, tier: str, targets: Sequence[str], environ: Mapping[str, str] | None = None
) -> tuple[list[str], str]:
    """The `nx` invocation one run of `targets` at `tier` makes, and why it reaches what it does.

    Raises:
        TierError: As `resolve`, `target_names` and `project_filter` do.
    """
    invocation, reason, _ = planned(repo, tier, targets, environ)
    return invocation, reason


def planned(
    repo: Repo, tier: str, targets: Sequence[str], environ: Mapping[str, str] | None = None
) -> tuple[list[str], str, e2e_session.Session | None]:
    """`command`'s invocation and reason, and the end-to-end session the run names, if any.

    A run of the end-to-end tier's target over two or more of the journey
    projects `e2e_session` runs together names them as one session, so its
    first task runs every selected journey in one pytest session; any other
    run names none.

    Raises:
        TierError: As `command` does, and if Nx could not say which projects the
            change reaches.
    """
    named = target_names(targets)
    scope = resolve(repo, tier, environ)
    narrowed = project_filter(environ)
    reason = scope.reason if narrowed is None else f"{scope.reason}, only {narrowed}'s side"
    left_out = excluded(repo, narrowed)
    session = None
    if e2e_session.TARGET in named:
        from repo_checks import checks_graph

        try:
            candidates = set(e2e_session.members(repo)) - set(left_out)
        except checks_graph.ProjectFileError as malformed:
            raise TierError(str(malformed)) from malformed
        # Nx is asked which members the change reaches only where there are two
        # to share a session; one member alone is its own session already.
        if len(candidates) > 1:
            reached = affected_projects(repo, scope, e2e_session.TARGET)
            session = e2e_session.begun(
                repo, candidates if reached is None else candidates & reached
            )
    widened = _over_every_crate(repo, scope, named, narrowed)
    if widened is not None:
        return (
            ["bunx", "nx", "run-many", "-t", *named, f"--projects={','.join(widened)}"],
            f"{reason}, and every project measuring a crate, because it reaches one and the "
            f"Rust coverage floor is over every crate",
            session,
        )
    return scope.nx(*named, exclude=left_out), reason, session


def reaches_a_crate(
    graph: Iterable[Project], reached: set[str], narrowed: ProjectFilter | None
) -> bool:
    """Whether a run over `reached`, on `narrowed`'s side, tests any crate."""
    from repo_checks import checks_graph

    return any(
        project.name in reached
        and checks_graph.RUST in project.tags
        and (narrowed is None or narrowed.admits(project.tags))
        for project in graph
    )


def _over_every_crate(
    repo: Repo, scope: Scope, targets: Sequence[str], narrowed: ProjectFilter | None
) -> list[str] | None:
    """The projects a run measuring some crate runs over, in name order, or none.

    They are the ones the change reaches and every one whose `test` target
    measures a crate, on `narrowed`'s side. None where the scope is already
    every project, where `test` is not among `targets`, or where the change
    reaches no crate: that run is the scope's own.

    Raises:
        TierError: If a project file is refused or Nx could not answer.
    """
    if scope.base is None or MEASURED_TARGET not in targets:
        return None
    from repo_checks import checks_graph

    try:
        graph = checks_graph.projects(repo)
    except checks_graph.ProjectFileError as malformed:
        raise TierError(str(malformed)) from malformed
    side = [p for p in graph if narrowed is None or narrowed.admits(p.tags)]
    measuring = {
        project.name
        for project in side
        if MEASURES_CRATES in str(project.targets.get(MEASURED_TARGET, {}).get("command", ""))
    }
    # Nx is asked only where the side holds a crate for the change to reach.
    if not measuring:
        return None
    tested = affected_projects(repo, scope, MEASURED_TARGET) or set()
    if not reaches_a_crate(graph, tested, narrowed):
        return None
    reached = tested.union(
        *(affected_projects(repo, scope, t) or set() for t in targets if t != MEASURED_TARGET)
    )
    return sorted(measuring | (reached & {project.name for project in side}))


def _git(repo: Repo, *arguments: str) -> str | None:
    """One git query's answer, or none where git refused it."""
    answer = run(["git", *arguments], cwd=repo.root)
    return answer.stdout.strip() if answer.returncode == 0 else None


def _commit(repo: Repo, variable: str, value: str) -> str:
    """The commit a caller-named base or head resolves to, refused unless it is one."""
    if not (SHA.match(value) or REF_NAME.match(value)):
        msg = (
            f"{variable}={value!r} is neither a plain ref name nor a commit SHA: a ref is "
            f"letters, digits and `. _ / -`, and a SHA is 7 to 64 lowercase hex digits"
        )
        raise TierError(msg)
    resolved = _git(repo, "rev-parse", "--verify", "--quiet", f"{value}^{{commit}}")
    if not resolved:
        msg = f"{variable}={value!r} names no commit in this checkout"
        raise TierError(msg)
    return resolved


def _merge_base(repo: Repo) -> tuple[str, str] | None:
    """The merge base of `HEAD` with the base branch, and the ref it was taken against.

    Raises:
        TierError: If `repo-policy.toml`'s base branch is not a plain ref name.
    """
    branch = repo.policy["repository"]["base_branch"]
    if not isinstance(branch, str) or not REF_NAME.match(branch):
        msg = f"repo-policy.toml's `repository.base_branch` {branch!r} is not a plain ref name"
        raise TierError(msg)
    for candidate in (f"origin/{branch}", branch):
        found = _git(repo, "merge-base", candidate, "HEAD")
        if found:
            return found, candidate
    return None


def _separated(listing: str) -> list[str]:
    """The paths a `-z` listing names."""
    return [path for path in listing.split("\0") if path]


def _changed(repo: Repo, base: str, head: str | None) -> list[str] | None:
    """Every path a diff from `base` touches, as Nx's own affected run reads it.

    Against the working tree where no head is named, untracked files included,
    and with renames split into the path they left and the one they took. None
    where git refused either query: a change nobody could list is not an empty
    one, and the caller has no ownership to scope by.
    """
    diff = _git(repo, "diff", "--name-only", "--no-renames", "-z", base, *([head] if head else []))
    if diff is None:
        return None
    paths = _separated(diff)
    if head is None:
        untracked = _git(repo, "ls-files", "--others", "--exclude-standard", "-z")
        if untracked is None:
            return None
        paths.extend(_separated(untracked))
    return sorted(set(paths))


def _project_roots(repo: Repo) -> list[str]:
    """Every project's root, repository-relative."""
    return [path.parent.relative_to(repo.root).as_posix() for path in repo.project_paths]


def _unowned(repo: Repo, paths: Sequence[str]) -> list[str]:
    """The paths no project's root holds."""
    roots = _project_roots(repo)
    return [path for path in paths if not any(path.startswith(f"{root}/") for root in roots)]


def tier_named(named: str) -> Tier:
    """The tier a caller named, narrowed at the boundary it came in through.

    Raises:
        TierError: If `named` is not one of `TIERS`.
    """
    try:
        return Tier(named)
    except ValueError:
        msg = f"unknown tier {named!r}: use {AFFECTED.value!r} (the default) or {ALL.value!r}"
        raise TierError(msg) from None


def resolve(repo: Repo, tier: str, environ: Mapping[str, str] | None = None) -> Scope:
    """What `tier` reaches in `repo` from here.

    Raises:
        TierError: If `tier` is not one of `TIERS`, `NX_BASE` or `NX_HEAD` is set
            to something that is not a plain ref name or SHA naming a commit, or
            the base branch `repo-policy.toml` declares is not a plain ref name.
    """
    environment = os.environ if environ is None else environ
    if tier_named(tier) is ALL:
        return Scope(None, None, "every project: the full sweep, as asked")

    named_head = environment.get(HEAD_VARIABLE, "")
    head = _commit(repo, HEAD_VARIABLE, named_head) if named_head else None
    named = environment.get(BASE_VARIABLE, "")
    if named:
        base = _commit(repo, BASE_VARIABLE, named)
        how = f"{BASE_VARIABLE}={named}"
    else:
        found = _merge_base(repo)
        if found is None:
            branch = repo.policy["repository"]["base_branch"]
            return Scope(
                None,
                None,
                f"every project: no merge base of HEAD with origin/{branch} or {branch} could "
                f"be derived, and the whole graph is what cannot miss a change",
            )
        base, against = found
        how = f"the merge base of HEAD with {against}"

    changed = _changed(repo, base, head)
    if changed is None:
        return Scope(
            None,
            None,
            f"every project: git could not list the change since {base[:12]} ({how}), so "
            f"which projects it reaches is unknown and the whole graph cannot miss it",
        )
    unowned = _unowned(repo, changed)
    if unowned:
        more = len(unowned) - NAMED_PATHS
        shown = ", ".join(unowned[:NAMED_PATHS]) + (f" and {more} more" if more > 0 else "")
        return Scope(
            None,
            None,
            f"every project: the change since {base[:12]} ({how}) touches {shown}, which no "
            f"project owns, so the graph cannot say which suites read it",
        )
    return Scope(base, head, f"the projects the change since {base[:12]} ({how}) reaches")


def affected_projects(repo: Repo, scope: Scope, target: str) -> set[str] | None:
    """The projects carrying `target` that `scope` reaches, or none for every one.

    Raises:
        TierError: If Nx could not answer.
    """
    if scope.base is None:
        return None
    head = [f"--head={scope.head}"] if scope.head is not None else []
    shown = run(
        [
            "bunx",
            "nx",
            "show",
            "projects",
            "--affected",
            f"--base={scope.base}",
            *head,
            f"--withTarget={target}",
            "--json",
        ],
        cwd=repo.root,
    )
    if shown.returncode != 0:
        msg = f"`nx show projects --affected` failed:\n{shown.stdout}{shown.stderr}"
        raise TierError(msg)
    listed = json.loads(shown.stdout)
    if not isinstance(listed, list) or not all(isinstance(name, str) for name in listed):
        msg = (
            f"`nx show projects --json` printed something other than a list of project "
            f"names: {shown.stdout}"
        )
        raise TierError(msg)
    return set(listed)


def release_branch_prefix(repo: Repo) -> str:
    """The head-branch prefix of the pull request `release-plz` opens.

    Raises:
        TierError: If `release-plz.toml` names none, so no pull request could be
            told apart as the release pull request.
    """
    workspace = repo.read_toml("release-plz.toml").get("workspace", {})
    prefix = workspace.get(RELEASE_BRANCH_KEY) if isinstance(workspace, dict) else None
    if not isinstance(prefix, str) or not prefix:
        msg = (
            f"release-plz.toml's [workspace] names no `{RELEASE_BRANCH_KEY}`, so the release "
            f"pull request the sweep runs on cannot be told apart from any other"
        )
        raise TierError(msg)
    return prefix


def select(repo: Repo, environ: Mapping[str, str] | None = None) -> Tier:
    """`all` for the release pull request, `affected` for every other run the forge names.

    The release pull request is where a batched release is gated before it
    ships, and the one run `just budgets-release-pr` measures maintenance on;
    an ordinary pull request and a push to the base branch are `affected`. Any
    other event — a hand dispatch of one job, or a run nothing here recognises
    — is `all`, because the whole graph is the answer that cannot miss anything.

    Raises:
        TierError: If `release-plz.toml` names no release branch prefix.
    """
    environment = os.environ if environ is None else environ
    match environment.get("GITHUB_EVENT_NAME", ""):
        case "pull_request":
            head = environment.get("GITHUB_HEAD_REF", "")
            return ALL if head.startswith(release_branch_prefix(repo)) else AFFECTED
        case "push":
            return AFFECTED
        case _:
            return ALL


def target_names(targets: Sequence[str]) -> tuple[str, ...]:
    """`targets`, each one shaped like a target name.

    They reach Nx's own argument list, so a value that is not a target name —
    an option-shaped one among them — is refused rather than handed on to
    change the invocation instead of naming what it runs.

    Raises:
        TierError: If a target is not shaped like a target name.
    """
    refused = [target for target in targets if not TARGET_NAME.match(target)]
    if refused:
        msg = (
            f"{', '.join(repr(t) for t in refused)} is not a target name: a target is "
            f"letters, digits and `- _ :`, starting with a letter"
        )
        raise TierError(msg)
    return tuple(targets)


def main(argv: list[str] | None = None) -> int:
    """`run` targets over a tier, or `select` the tier a CI run is for."""
    parser = argparse.ArgumentParser(prog="gate-tier", description=__doc__)
    parser.add_argument("verb", choices=("run", "select"))
    parser.add_argument("tier", nargs="?", help=f"one of {', '.join(TIERS)}, for run")
    parser.add_argument("targets", nargs="*", help="the Nx targets to run, for run")
    parser.add_argument("--root", default=".", help="the tree to read (default: the cwd)")
    parsed = parser.parse_args(argv)
    repo = Repo(Path(parsed.root))

    try:
        if parsed.verb == "select":
            print(select(repo))
            return 0
        if parsed.tier is None or not parsed.targets:
            parser.error("run needs a tier and at least one target")
        invocation, reason, session = planned(repo, parsed.tier, parsed.targets)
    except TierError as error:
        print(f"gate-tier: refused: {error}", file=sys.stderr)
        return REFUSED
    print(f"gate-tier: {parsed.tier}: {reason}", file=sys.stderr)
    print(f"gate-tier: {' '.join(invocation)}", file=sys.stderr)
    environment = dict(os.environ)
    if session is not None:
        print(
            f"gate-tier: one end-to-end session over {', '.join(session.projects)}",
            file=sys.stderr,
        )
        environment[e2e_session.VARIABLE] = session.encode()
    try:
        return run(
            [*invocation, "--output-style=stream"],
            cwd=repo.root,
            env=environment,
            capture=False,
        ).returncode
    finally:
        if session is not None:
            e2e_session.record_path(repo, session).unlink(missing_ok=True)


if __name__ == "__main__":
    sys.exit(main())
