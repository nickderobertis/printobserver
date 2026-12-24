"""The commands the recipes and hooks run that do something rather than check it."""

from __future__ import annotations

import os
import re
import shutil
import sys
from collections.abc import Mapping
from dataclasses import dataclass
from pathlib import Path

from repo_checks import checks_graph, gate_tier
from repo_checks.model import RELEASE, PolicyValueError, Repo, toolchain_tools
from repo_checks.platforms import PlatformError, descriptor
from repo_checks.shell import run
from repo_checks.windows_lint import install_target

CONVENTIONAL = re.compile(r"^(?P<type>[a-z]+)(?:\([^)]+\))?!?: .+")


def install_tools(repo: Repo, named: str | None = None) -> int:
    """Put every tool `repo-policy.toml` declares on PATH, at the release it holds.

    A tool already on PATH is skipped when the policy holds it at no release, or
    when it answers the held one. A copy answering any other — a cache restored
    from before a bump, or an install that predates the pin — is replaced; and
    one still answering another once that install is done, because a copy
    earlier on PATH shadows it, is refused naming where it is rather than
    accepted. A declaration the installer cannot act on is refused before
    anything is installed.

    A tool declared `bootstrap = false` is one job's rather than every host's,
    and is left alone unless it is `named`; naming one installs that tool alone.

    A tool declaring `provided_by` is one the host may already provide under
    another name — PowerShell, which every Windows host carries as `powershell`.
    Any of those commands on PATH and nothing is installed, at any release: a
    copy this repository did not install is not one it holds at a release.

    What it says is what the caller could not already work out. A tool absent
    from PATH is installed with no line of its own, because the install itself
    names what it put where; what is said instead is the one thing an install
    cannot say, which is why a copy that was already there is being replaced.
    """
    try:
        declared = toolchain_tools(repo)
    except PolicyValueError as malformed:
        print(f"{malformed}. Correct it; nothing was installed.", file=sys.stderr)
        return 1
    if named is not None:
        tools = tuple(tool for tool in declared if tool.command == named)
        if not tools:
            print(
                f"`repo-policy.toml` declares no toolchain tool `{named}`. Declare one of: "
                f"{', '.join(sorted(tool.command for tool in declared))}.",
                file=sys.stderr,
            )
            return 1
    else:
        tools = tuple(tool for tool in declared if tool.bootstrap)
    if named is None and install_target(repo) != 0:
        print("failed to add the Windows target's standard library", file=sys.stderr)
        return 1
    for tool in tools:
        if tool.provided_by and _provider(tool.provided_by) is not None:
            continue
        present = shutil.which(tool.command)
        if present is not None:
            answered = _release_of(present) if tool.version is not None else None
            if tool.version is None or answered == tool.version:
                continue
            print(
                f"{tool.command} at {present} answers {answered or 'no release'}, not the held "
                f"{tool.version}: installing {tool.version}",
                file=sys.stderr,
            )
        result = run(tool.install_argv, cwd=repo.root, capture=False)
        if result.returncode != 0:
            print(
                f"failed to install {tool.command}. Run `{' '.join(tool.install_argv)}` by hand.",
                file=sys.stderr,
            )
            return 1
        if tool.version is None:
            continue
        installed = shutil.which(tool.command)
        if installed is None:
            print(
                f"{tool.command} is on no directory PATH names after installing {tool.version}: "
                f"the install put it somewhere this shell does not look. Put that directory on "
                f"PATH — the install said where it wrote — and run this again.",
                file=sys.stderr,
            )
            return 1
        answered = _release_of(installed)
        if answered != tool.version:
            print(
                f"{tool.command} at {installed} still answers {answered or 'no release'} after "
                f"installing {tool.version}: a copy earlier on PATH shadows the one installed. "
                f"Remove it, or put the installed one first on PATH.",
                file=sys.stderr,
            )
            return 1
    return 0


def _provider(candidates: tuple[str, ...]) -> str | None:
    """The first of `candidates` on PATH, or none where the host carries none."""
    return next((found for name in candidates if (found := shutil.which(name))), None)


def _release_of(program: str) -> str | None:
    """The release `program` answers `--version` with, or none if it names none."""
    answer = run([program, "--version"], timeout=60)
    if answer.returncode != 0:
        return None
    found = RELEASE.search(answer.stdout)
    return found.group() if found else None


def tool_version(repo: Repo, command: str) -> int:
    """Print `version=<release>`: the release `repo-policy.toml` holds `command` at.

    The one line a workflow step appends to `GITHUB_OUTPUT`, so that a job
    installing the tool prebuilt installs the release the toolchain holds rather
    than a second statement of it.
    """
    try:
        declared = {tool.command: tool for tool in toolchain_tools(repo)}
    except PolicyValueError as malformed:
        print(f"{malformed}.", file=sys.stderr)
        return 1
    if command not in declared:
        print(
            f"`repo-policy.toml` declares no toolchain tool `{command}`. "
            f"Declare one of: {', '.join(sorted(declared))}.",
            file=sys.stderr,
        )
        return 1
    held = declared[command].version
    if held is None:
        print(
            f"`repo-policy.toml` holds `{command}` at no release. Add `version` to its "
            f"`[[toolchain.tool]]` entry.",
            file=sys.stderr,
        )
        return 1
    print(f"version={held}")
    return 0


def install_hooks(repo: Repo) -> int:
    """Point git at the committed hooks, and configure this clone's LFS filter.

    Where this tree is a git repository. The LFS filter is configured in the
    clone's own config (`git lfs install --local`) rather than the user's, so
    nothing outside the repository changes; `--skip-repo` because the hooks are
    the committed `.githooks`, whose `pre-push` hands a push to `git lfs`, and
    git-lfs writing its own beside them would leave files in the tree.
    """
    if not (repo.root / ".git").exists():
        return 0
    run(["git", "config", "core.hooksPath", ".githooks"], cwd=repo.root, check=True)
    configured = run(["git", "lfs", "install", "--local", "--skip-repo"], cwd=repo.root)
    if configured.returncode != 0:
        print(
            f"`git lfs install --local` failed: {configured.stderr.strip() or configured.stdout}"
            f". Run `just install-tools git-lfs`, then `just bootstrap` again.",
            file=sys.stderr,
        )
        return 1
    return 0


def commit_msg(repo: Repo, message_file: Path) -> int:
    """Refuse an authored commit subject that is not a Conventional Commit.

    The subject git writes for a merge it is completing is not one anybody
    authored, so it is admitted as written; everything else is held to the
    declared type list.
    """
    subject = message_file.read_text(encoding="utf-8").splitlines()[0].strip()
    if subject.startswith("#") or not subject:
        return 0
    if _a_merge_is_in_progress(repo):
        return 0
    return _rule_on_subject(repo, subject, "commit subject")


def _a_merge_is_in_progress(repo: Repo) -> bool:
    """Whether git is part-way through a merge it is writing this commit for.

    Publishing a branch of this repository merges the base into it first, and
    git — not a person — writes `Merge remote-tracking branch 'origin/main'
    into <branch>` for that commit. Holding a subject nobody typed to
    Conventional Commits refused the merge, so no branch could be published
    once `main` had moved under it.

    What distinguishes that commit is its *state*, not its wording: git writes
    `MERGE_HEAD` into the git directory when a merge starts and removes it once
    the merge commit is made, so it is present exactly while git is completing
    one and absent for an ordinary commit whatever its subject says. Reading
    the subject instead would hand anybody a bypass of the whole convention by
    typing one word, because `Merge branch 'main'` typed by a person is
    textually identical to what git generates.

    `run` drops the variables naming a repository, so this asks about the tree
    the hook was pointed at rather than about whichever repository an outer
    git invocation happened to name. A tree that is no git repository
    at all answers no, and its subject is ruled on as usual.
    """
    located = run(["git", "rev-parse", "--verify", "--quiet", "MERGE_HEAD"], cwd=repo.root)
    return located.returncode == 0


def pr_title(repo: Repo) -> int:
    """Refuse a pull-request title that is not a Conventional Commit subject."""
    import os

    title = os.environ.get("PR_TITLE", "").strip()
    if not title:
        print("PR_TITLE is empty. Pass the pull-request title in the environment.", file=sys.stderr)
        return 1
    return _rule_on_subject(repo, title, "pull-request title")


def _rule_on_subject(repo: Repo, subject: str, what: str) -> int:
    """Hold one subject to the type list `repo-policy.toml` declares."""
    admitted = [
        *repo.policy["commits"]["release_types"],
        *repo.policy["commits"]["non_release_types"],
    ]
    match = CONVENTIONAL.match(subject)
    if not match:
        print(
            f"{what} is not a Conventional Commit: {subject!r}\n"
            f"Use `<type>(<scope>): <subject>`, with type one of "
            f"{', '.join(sorted(admitted))}.",
            file=sys.stderr,
        )
        return 1
    if match["type"] not in admitted:
        print(
            f"{what} uses type `{match['type']}`, which `repo-policy.toml` does not "
            f"admit. Use one of {', '.join(sorted(admitted))}.",
            file=sys.stderr,
        )
        return 1
    return 0


def docs_schemas_write(repo: Repo) -> int:
    """Write the generated schema document from the schema set the contracts write.

    The one way that document is produced. It is regenerated rather than edited,
    and `just check-repo` refuses a tree whose committed document is not what
    this writes.
    """
    from repo_checks.docs import docs_policy, schema_document_text

    policy = docs_policy(repo)
    target = repo.path(policy.schema_document)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(schema_document_text(repo, policy), encoding="utf-8")
    return 0


def _total_of(report: str, column: int) -> str:
    """The figure in `column` of a coverage report's `TOTAL` row, or `unknown`.

    `cargo llvm-cov report --summary-only` and `coverage report` both end in a
    `TOTAL` row; the line-coverage percentage is the ninth figure after the name in the first
    and the last column of the second.
    """
    for line in reversed(report.splitlines()):
        words = line.split()
        if words[:1] == ["TOTAL"] and len(words) > column:
            return words[column]
    return "unknown"


@dataclass(frozen=True, slots=True)
class ExemptionEntry:
    """One `gate.coverage.exemptions.<platform>` table, narrowed to its four fields."""

    #: The Rust target of the platform the entry is keyed by.
    target: str
    #: The toolchain release whose profile reader refuses.
    toolchain: str
    #: Every line that refusal prints.
    diagnostics: tuple[str, ...]
    #: The upstream issue describing the refusal on that target.
    reference: str

    @staticmethod
    def read(declared: Mapping[str, object], where: str) -> ExemptionEntry | list[str]:
        """The entry, or every sentence naming what the table lacks."""
        refusals = [
            f"{where} states no `{field}`"
            for field in ("target", "toolchain", "diagnostics", "reference")
            if not declared.get(field)
        ]
        for field in ("target", "toolchain", "reference"):
            value = declared.get(field)
            if value and not isinstance(value, str):
                refusals.append(f"{where} states `{field}` as {value!r} rather than a string")
        diagnostics = declared.get("diagnostics")
        lines = (
            [d for d in diagnostics if isinstance(d, str) and d]
            if isinstance(diagnostics, list)
            else []
        )
        if diagnostics and (not isinstance(diagnostics, list) or len(lines) != len(diagnostics)):
            refusals.append(
                f"{where} states `diagnostics` as {diagnostics!r} rather than a list of strings"
            )
        if refusals:
            return refusals
        return ExemptionEntry(
            target=str(declared["target"]),
            toolchain=str(declared["toolchain"]),
            diagnostics=tuple(lines),
            reference=str(declared["reference"]),
        )


@dataclass(frozen=True, slots=True)
class Exemption:
    """Whether a platform's unreadable Rust profile is exempt by policy.

    `outcome` is the one line printed where the exemption applies; `refusals`
    are the sentences naming what the entry lacks where it does not. Neither,
    and the floor was missed with no exemption in play.
    """

    outcome: str | None = None
    refusals: tuple[str, ...] = ()

    @property
    def applies(self) -> bool:
        """Whether the platform's report is exempt."""
        return self.outcome is not None


def _exempt(repo: Repo, floors: Mapping[str, object], stderr: str) -> Exemption:
    """Read this platform's coverage exemption against the policy and the report.

    An exemption is an entry under `gate.coverage.exemptions` keyed by the
    platform this gate runs as (`PRINTOBSERVER_PLATFORM`); it names the Rust
    target `AGENTS.md`'s supported-platform list gives that platform and no
    other, the toolchain release whose profile reader refuses, every
    diagnostic that refusal prints, and an upstream issue describing the
    refusal on that target. A missing platform variable, or a platform with
    no entry, is no exemption and no refusal: the floor was missed.
    """
    platform_id = os.environ.get("PRINTOBSERVER_PLATFORM", "")
    exemptions = floors.get("exemptions")
    declared = exemptions.get(platform_id) if isinstance(exemptions, dict) else None
    if not isinstance(declared, dict):
        return Exemption()
    where = f"the coverage exemption for `{platform_id}`"
    entry = ExemptionEntry.read(declared, where)
    if isinstance(entry, list):
        return Exemption(refusals=tuple(entry))
    refusals: list[str] = []
    if not entry.reference.startswith("https://github.com/"):
        refusals.append(
            f"{where} names `{entry.reference}` as its reference, and an exemption is held to "
            f"an upstream issue on GitHub"
        )
    try:
        target = descriptor(repo, platform_id).target
    except PlatformError:
        refusals.append(f"{where} names a platform AGENTS.md's supported-platform list does not")
        return Exemption(refusals=tuple(refusals))
    if entry.target != target:
        refusals.append(
            f"{where} names target `{entry.target}`, and that platform's Rust target is `{target}`"
        )
    if refusals:
        return Exemption(refusals=tuple(refusals))
    missing = [d for d in entry.diagnostics if d not in stderr]
    if missing:
        return Exemption(
            refusals=(
                f"{where} did not apply: the profile reader did not print {missing!r}, so the "
                f"floor was missed rather than unreadable",
            )
        )
    outcome = f"no readable profile on {target}, exempt by policy: {entry.toolchain}; "
    return Exemption(outcome=outcome + entry.reference)


#: What `pyproject.toml`'s coverage report reads the platform it is made on off.
COVERAGE_HOST = "PRINTOBSERVER_COVERAGE_HOST"
#: Where a CI job keeps its Python coverage data rather than ruling on it: the
#: file `coverage` writes it to, which the `budgets` job combines.
COVERAGE_KEEP = "PRINTOBSERVER_COVERAGE_KEEP"
#: The name a `lint` job keeps its data under, beside each platform's.
LINT_DATA = "lint"
#: The record beside a kept half naming the sources it reported over, and what
#: that record holds for every source.
INCLUDED_SUFFIX = ".include"
ANY_SOURCE = "*\n"
#: What `sys.platform` a report is made for, by a supported platform's family.
HOSTS = (("linux-", "linux"), ("macos-", "darwin"), ("windows-", "win32"))


@dataclass(frozen=True, slots=True)
class Measured:
    """Whose code one coverage report is over.

    `None` is every project's — the full sweep, and what a report made by hand
    is over. A tuple is what one affected run's tests measured: for Rust every
    crate root, or none where that run reached no crate, and for Python the
    `[tool.coverage.run]` source directories of the projects it reached.
    """

    rust: tuple[str, ...] | None = None
    python: tuple[str, ...] | None = None
    #: Why the report is over what it is over, as a reader is told it.
    reason: str = "every project"

    def rust_ignored(self, repo: Repo) -> str | None:
        """The filename pattern leaving every crate this run did not reach out of the report."""
        if self.rust is None:
            return None
        left = [d.name for d in repo.crate_dirs if f"crates/{d.name}" not in self.rust]
        if not left:
            return None
        names = "|".join(re.escape(name) for name in left)
        return rf"(^|[/\\])crates[/\\]({names})[/\\]"

    def python_included(self) -> str | None:
        """The `--include` naming the source directories this run reached."""
        return None if self.python is None else ",".join(f"{root}/*" for root in self.python)


def measured_for(repo: Repo, tier: str) -> Measured:
    """Whose code `tier`'s tests measured, for each ecosystem's floor to rule on.

    The Rust floor is one figure over every crate, so an affected run reaching
    any crate measures them all (`gate_tier`) and is reported over them all: the
    sweep's own figure, rather than a subset's that a crate under the floor
    fails whatever the change did. A run reaching no crate reports none.

    The Python report is over the sources of the projects reached. A project's
    code is covered by its own tests and by those of the projects depending on
    it, and every one of those is affected whenever it is, so each file's figure
    is the sweep's.

    Narrowed to one side of a tag by `PRINTOBSERVER_GATE_PROJECTS`, as the test
    tier beside it was, the report is over that side's projects alone, each
    ecosystem at its own floor. The CI jobs split on `platform:independent`
    (`just ci-measured`): `lint` reports the tagged projects' sources, which
    their own tests measure, and each `test` job every other project's.

    Raises:
        TierError: If the tier or the base it is resolved against is refused,
            or a project file or the coverage sources are not what they must be.
    """
    scope = gate_tier.resolve(repo, tier)
    narrowed = gate_tier.project_filter()
    reached = gate_tier.affected_projects(repo, scope, gate_tier.MEASURED_TARGET)
    if reached is None and narrowed is None:
        return Measured(reason=scope.reason)
    try:
        declared = checks_graph.projects(repo)
    except checks_graph.ProjectFileError as malformed:
        raise gate_tier.TierError(str(malformed)) from malformed
    side = [p for p in declared if narrowed is None or narrowed.admits(p.tags)]
    graph = [project for project in side if reached is None or project.name in reached]
    rust: tuple[str, ...] = ()
    if reached is None or gate_tier.reaches_a_crate(declared, reached, narrowed):
        rust = tuple(project.root for project in side if checks_graph.RUST in project.tags)
    reason = scope.reason if narrowed is None else f"{scope.reason}, only {narrowed}'s side"
    if reached is not None and rust:
        reason = f"{reason}, and every crate, because it reaches one"
    return Measured(rust=rust, python=measured_sources(repo, graph), reason=reason)


def measured_sources(repo: Repo, graph: list[checks_graph.Project]) -> tuple[str, ...]:
    """The Python coverage sources `pyproject.toml` declares that lie under `graph`'s roots.

    Raises:
        TierError: If those sources are not a list of paths, which would read as
            no source at all and leave the Python floor unruled.
    """
    sources = repo.read_toml("pyproject.toml")["tool"]["coverage"]["run"]["source"]
    if not isinstance(sources, list) or not all(isinstance(s, str) and s for s in sources):
        msg = "pyproject.toml's `tool.coverage.run.source` is not a list of source paths"
        raise gate_tier.TierError(msg)
    return tuple(
        source
        for source in sources
        if any(source.startswith(f"{project.root}/") for project in graph)
    )


def coverage(repo: Repo, measured: Measured | None = None, keep: Path | None = None) -> int:
    """Fail the build below the line-coverage floors `repo-policy.toml` records.

    Pass or fail, each ecosystem's per-file table is printed before the floor is
    ruled on and one line at the end states each measured total beside its
    floor, so every platform's figures are in its log — a hosted floor miss is
    read off the table rather than reproduced. A platform whose toolchain cannot
    read the profiles its own instrumentation writes states that as a distinct
    outcome, under an exemption `_exempt` holds to policy.

    `measured` scopes the report to what an affected run's tests measured, at
    the same floors; absent, it is over every project.

    `keep` is where a CI job keeps its combined Python data instead of ruling
    on it: the source a project owns and the tests measuring it can sit on two
    sides of the `platform:independent` tag, so neither job's half measures the
    whole of it, and the `budgets` job combines the halves and rules on the
    floor (`coverage_combine`). The Python figure is still printed, as one
    half's; the Rust floor is ruled on here, because every crate's tests are
    in this half.
    """
    scope = Measured() if measured is None else measured
    floors = repo.policy["gate"]["coverage"]
    failed = False
    if measured is not None:
        print(f"coverage: over {scope.reason}")

    rust_total = "not measured: this run's tests reached no crate"
    if scope.rust != ():
        ignored = scope.rust_ignored(repo)
        rust = run(
            [
                "cargo",
                "llvm-cov",
                "report",
                "--summary-only",
                f"--fail-under-lines={floors['rust']}",
                *([f"--ignore-filename-regex={ignored}"] if ignored else []),
            ],
            cwd=repo.root,
        )
        print(rust.stdout, end="")
        rust_total = _total_of(rust.stdout, 9)
        if rust.returncode != 0:
            exempt = _exempt(repo, floors, rust.stderr)
            if exempt.applies:
                rust_total = "no readable profile, exempt"
                print(exempt.outcome)
            else:
                print(rust.stderr, file=sys.stderr)
                for refusal in exempt.refusals:
                    print(refusal, file=sys.stderr)
                print(
                    f"Rust line coverage is below the {floors['rust']}% floor. Add tests that "
                    f"drive the uncovered lines, or explain the floor change in AGENTS.md.",
                    file=sys.stderr,
                )
                failed = True

    python_total = "not measured: this run's tests reached no Python source"
    if keep is not None:
        # Which sources this half reported over, beside its data, so the
        # combined report is over what the two halves' tests reached and no
        # more: an affected run's report leaves out what it did not reach.
        keep.parent.mkdir(parents=True, exist_ok=True)
        _included_path(keep).write_text(
            ANY_SOURCE if scope.python is None else "".join(f"{one}\n" for one in scope.python),
            encoding="utf-8",
        )
    if scope.python != ():
        python = run(["uv", "run", "-q", "coverage", "combine"], cwd=repo.root)
        if python.returncode not in (0, 1):
            print(python.stderr, file=sys.stderr)
            failed = True
        # The report is made on the host the suites ran on, so a line this
        # platform's hosts never reach — marked `# pragma: unreached on
        # <platform>` — is not counted here, and stays counted on every platform
        # whose hosts reach it.
        included = scope.python_included()
        if keep is not None:
            data = repo.root / ".coverage"
            if not data.is_file():
                print(f"coverage: no Python data to keep at {data}", file=sys.stderr)
                return 1
            shutil.copyfile(data, keep)
        report = run(
            [
                "uv",
                "run",
                "-q",
                "coverage",
                "report",
                *([] if keep is not None else [f"--fail-under={floors['python']}"]),
                *([f"--include={included}"] if included else []),
            ],
            cwd=repo.root,
            env={**os.environ, COVERAGE_HOST: sys.platform},
        )
        print(report.stdout, end="")
        python_total = _total_of(report.stdout, -1)
        if keep is not None:
            python_total = (
                f"{python_total} over this half's tests, kept at {keep} for the `budgets` "
                f"job's combined report, which rules on the floor"
            )
        if report.returncode != 0:
            print(
                f"Python line coverage is below the {floors['python']}% floor. Add tests "
                f"that drive the uncovered lines.",
                file=sys.stderr,
            )
            failed = True

    print(
        f"coverage: rust lines {rust_total} (floor {floors['rust']}%), "
        f"python lines {python_total} (floor {floors['python']}%)"
    )
    return 1 if failed else 0


def _included_path(data: Path) -> Path:
    """Where the sources a kept half reported over are written, beside its data."""
    return data.with_name(f"{data.name}{INCLUDED_SUFFIX}")


def _included(repo: Repo, data: Path) -> tuple[str, ...] | None:
    """The sources a kept half reported over, none for every source.

    Each must be one `pyproject.toml` declares, so a record can only name what a
    report is over, never narrow it to something else; and a half naming any
    must have kept the data measuring them.

    Raises:
        ValueError: If the half kept no such record, names a source no
            configuration declares, or names sources and kept no data.
    """
    record = _included_path(data)
    if not record.is_file():
        msg = f"{record} is absent, so which sources that half reached is unknown"
        raise ValueError(msg)
    text = record.read_text(encoding="utf-8")
    if text == ANY_SOURCE:
        named: tuple[str, ...] | None = None
    else:
        named = tuple(line for line in text.splitlines() if line)
        declared = set(_declared_sources(repo))
        unknown = [one for one in named if one not in declared]
        if unknown:
            msg = (
                f"{record} names {', '.join(unknown)}, which `pyproject.toml` declares no "
                f"coverage source"
            )
            raise ValueError(msg)
    if named != () and not data.is_file():
        msg = f"{record} names the sources that half reached, and it kept no data at {data}"
        raise ValueError(msg)
    return named


def _declared_sources(repo: Repo) -> list[str]:
    """Every coverage source `pyproject.toml` declares."""
    sources = repo.read_toml("pyproject.toml")["tool"]["coverage"]["run"]["source"]
    return [one for one in sources if isinstance(one, str)] if isinstance(sources, list) else []


def _host_of(repo: Repo, platform: str) -> str | None:
    """The `sys.platform` the hosts of `platform` report, or none unless the list names it.

    The whole identifier is held to `AGENTS.md`'s supported-platform list, so a
    file named for no platform there — `linux-nonsense` as surely as
    `solaris-sparc` — is refused rather than reported under its family.
    """
    from repo_checks.platforms import supported

    if platform not in {one.id for one in supported(repo)}:
        return None
    return next((host for prefix, host in HOSTS if platform.startswith(prefix)), None)


def coverage_combine(repo: Repo, directory: Path) -> int:
    """Rule on the Python floor over each platform's whole gate, from the halves CI kept.

    `directory` holds the data the `lint` job kept, under `lint`, and the data
    each platform's `test` job kept, under that platform's id. For every
    platform present, its data and `lint`'s are combined and reported at the
    floor `repo-policy.toml` records, over every source `pyproject.toml`
    declares, with that platform's `# pragma: unreached on <platform>` lines
    left out as its own report would — which is the report the gate made on
    that platform when it ran every project's tests. Any platform below the
    floor fails, and so does a directory holding no `lint` data or no
    platform's at all, or a file naming no supported platform.
    """
    floor = repo.policy["gate"]["coverage"]["python"]
    lint = directory / LINT_DATA
    # A half is named by its data or by its record of what it reached, so one
    # that recorded sources and lost its data is refused rather than unseen.
    platforms = (
        sorted(
            {
                path.name.removesuffix(INCLUDED_SUFFIX)
                for path in directory.iterdir()
                if path.is_file() and not path.name.startswith(".")
            }
            - {LINT_DATA}
        )
        if directory.is_dir()
        else []
    )
    if not _included_path(lint).is_file():
        print(
            f"coverage-combine: refused: no `{LINT_DATA}` data under {directory}", file=sys.stderr
        )
        return 1
    if not platforms:
        print(f"coverage-combine: refused: no platform's data under {directory}", file=sys.stderr)
        return 1
    failed = False
    totals: list[str] = []
    for platform in platforms:
        host = _host_of(repo, platform)
        if host is None:
            print(
                f"coverage-combine: refused: `{platform}` under {directory} names no supported "
                f"platform, so no report could leave out the lines its hosts never reach",
                file=sys.stderr,
            )
            failed = True
            continue
        halves = (lint, directory / platform)
        try:
            reached = [_included(repo, half) for half in halves]
        except ValueError as error:
            print(f"coverage-combine: refused: {error}", file=sys.stderr)
            failed = True
            continue
        sources = (
            None
            if any(one is None for one in reached)
            else sorted({source for one in reached for source in one or ()})
        )
        if sources == []:
            totals.append(f"{platform} not measured: neither half's tests reached a source")
            continue
        present = [half for half in halves if half.is_file()]
        combined = directory / f".combined-{platform}"
        combined.unlink(missing_ok=True)
        merged = run(
            [
                "uv",
                "run",
                "-q",
                "coverage",
                "combine",
                "--keep",
                f"--data-file={combined}",
                *(str(half) for half in present),
            ],
            cwd=repo.root,
        )
        if merged.returncode != 0:
            print(f"{merged.stdout}{merged.stderr}", file=sys.stderr)
            failed = True
            continue
        report = run(
            [
                "uv",
                "run",
                "-q",
                "coverage",
                "report",
                f"--data-file={combined}",
                f"--fail-under={floor}",
                *([] if sources is None else [f"--include={','.join(f'{s}/*' for s in sources)}"]),
            ],
            cwd=repo.root,
            env={**os.environ, COVERAGE_HOST: host},
        )
        print(f"coverage-combine: {platform} with lint\n{report.stdout}", end="")
        totals.append(f"{platform} {_total_of(report.stdout, -1)}")
        if report.returncode != 0:
            print(report.stderr, file=sys.stderr, end="")
            print(
                f"Python line coverage on {platform} is below the {floor}% floor. Add tests "
                f"that drive the uncovered lines.",
                file=sys.stderr,
            )
            failed = True
    print(f"coverage-combine: python lines {', '.join(totals)} (floor {floor}%)")
    return 1 if failed else 0
