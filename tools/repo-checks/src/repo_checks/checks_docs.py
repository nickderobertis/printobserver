"""The agent-facing documentation, held to the things it documents.

Each check here reads the tree rather than the document's own claims about
itself.

`skill` holds the committed skill to being an Agent Skill and its prose to what a
system prompt can afford. The file opens with a YAML frontmatter block — a
mapping whose `name` is the skill's directory's name and follows agentskills.io's
rules, and whose `description` is a non-empty string of at most 1,024
characters — and what a turn sends is the prose after it, which opens with a
`# ` heading. That prose, and only that, is held to the two bounds
`repo-policy.toml` declares, to the nine things it owes in its own text, to
linking every declared reference document, and to carrying no reference
material of its own — an argument list, an output description, a schema
fragment or a worked example, in whatever form. The skill is sent as the system
prompt of every supervision turn, so its length is paid on every turn of every
print; a skill that restates the reference documentation crowds out the picture
of the print it is supposed to be looking at.

`skill_directory` holds the skill's directory to carrying itself. `gh skill
install` installs that directory alone and drops every symlink in it, and the
installed server runs the agent from beside the installed skill, so a symlink
under it is refused, and so is a relative link from the skill or from any
document under it that leaves the directory or names anything but a regular
file inside it.

`link_symlinks` holds every committed document to links the forge can follow.
GitHub does not follow a directory symlink when it resolves a relative link, so
a link reaching its target only through one is a 404 there.

`reference` holds each declared document to its declared headings, to an opening
statement that says what it covers and is true of the document itself, and to
inventories that are complete against **the thing they inventory** — the command
surface the program declares, the operations the server serves, the crates the
workspace declares, the tiers the configuration declares, the fields the
contracts' rejection type declares. A document cannot be complete by listing
less.

`schema_document` holds the generated schema document to the schema set the
contracts' own generation target maintains, in both directions.
"""

from __future__ import annotations

import json
import os
import posixpath
import re
import tomllib
from collections.abc import Iterable
from dataclasses import dataclass
from pathlib import Path, PurePosixPath

import yaml

from repo_checks.docs import (
    DocsPolicy,
    Document,
    UnclosedFrontmatterError,
    docs_policy,
    entries_of,
    entry_body,
    headings_of,
    links_of,
    opening_statement,
    schema_document_text,
    schema_members,
    section_of,
    skill_prose,
)
from repo_checks.model import (
    UNCOMMITTED_DIRECTORIES,
    PolicyValueError,
    Repo,
    policy_string_list,
    policy_table,
)
from repo_checks.parsing import MarkerBlockMissingError

#: A markdown table's cell separator, which needs two of them to be a row.
TABLE_ROW = re.compile(r"\|.*\|")

#: A command-line option as a document writes one.
OPTION = re.compile(r"(?<![\w-])--[a-z][a-z0-9-]*")

#: A backticked token, which is how a document names something in the tree.
BACKTICKED = re.compile(r"`([^`]+)`")

#: A word that could be the name of an option or of a value a request carries.
#:
#: Compound rather than any word: `reason` is a field of every mutating request
#: and is also the ordinary English word the skill has to use, while `print_id`,
#: `duration-s` and `image_path` are spellings nothing but this surface has.
COMPOUND = re.compile(r"(?<![\w-])[A-Za-z][A-Za-z0-9]*(?:[_-][A-Za-z0-9]+)+(?![\w-])")

#: Punctuation that makes a line a fragment of a JSON document or schema.
SCHEMA_PUNCTUATION = ('":', '{"', "$ref", "oneOf", "$defs")

#: A command whose option takes a document of a contracted shape, by the option
#: and the generated schema of that shape: its command-surface entry names every
#: field the shape requires and shows one whole command carrying it, both held
#: to that schema, so a reader composing the document from that entry alone
#: sends one the server reads.
DOCUMENT_SHAPES: dict[str, tuple[str, str]] = {"start-print": ("--manifest", "JobManifest")}

#: The sentence an entry names the required fields of its document in.
MUST_CARRY = re.compile(r"must carry ((?:`[a-z_]+`(?:,? and |, )?)+)")

#: A field a `MUST_CARRY` sentence names.
FIELD_SPAN = re.compile(r"`([a-z_]+)`")

#: What an entry of the command-surface document owes beside its arguments.
COMMAND_ENTRY_LABELS = ("**Output.**", "**Failures.**")

#: The shape a document writes a test function's name in.
TEST_NAME = re.compile(r"^[a-z][a-z0-9_]{19,}$")

#: What agentskills.io allows a skill's `name` to be: 1 to 64 lowercase ASCII
#: letters, digits and hyphens, neither opening nor closing with a hyphen and
#: never carrying two in a row.
SKILL_NAME = re.compile(r"^(?!-)(?!.*--)[a-z0-9-]{1,64}(?<!-)$")

#: The most characters agentskills.io allows a skill's `description` to be.
SKILL_DESCRIPTION_MAX = 1024

#: A code span, whose text is shown rather than rendered.
CODE_SPAN = re.compile(r"(`+)(?:(?!\1).)+?\1")

#: A link target that names no path in this tree: a URL or a mail address.
NOT_A_PATH = ("://", "mailto:")


@dataclass(frozen=True, slots=True)
class CommandOption:
    """One CLI spelling and the request field it supplies."""

    option: str
    field: str


@dataclass(frozen=True, slots=True)
class Command:
    """The part of a generated command declaration the documentation reads."""

    name: str
    operation: str | None
    options: tuple[CommandOption, ...]


@dataclass(frozen=True, slots=True)
class Surface:
    """The command surface, read off the artifact the program generates."""

    commands: dict[str, Command]
    operations: tuple[str, ...]
    options: frozenset[str]
    fields: frozenset[str]


def _name(value: object, where: str) -> str:
    """Read a required name at the JSON boundary.

    Raises:
        ValueError: If the value is not a nonempty string.
    """
    if not isinstance(value, str) or not value.strip():
        msg = f"{where} must be a nonempty string"
        raise ValueError(msg)
    return value


def _command(value: object, where: str) -> Command:
    """Narrow one manifest command before any documentation rule consumes it.

    Raises:
        ValueError: If the command or any option has the wrong shape.
    """
    if not isinstance(value, dict):
        msg = f"{where} must be an object"
        raise ValueError(msg)
    name = _name(value.get("command"), f"{where}.command")
    operation = value.get("operation")
    if operation is not None:
        operation = _name(operation, f"{where}.operation")
    options = value.get("options")
    if not isinstance(options, list):
        msg = f"{where}.options must be a list"
        raise ValueError(msg)
    parsed = []
    for index, option in enumerate(options):
        site = f"{where}.options[{index}]"
        if not isinstance(option, dict):
            msg = f"{site} must be an object"
            raise ValueError(msg)
        parsed.append(
            CommandOption(
                option=_name(option.get("option"), f"{site}.option"),
                field=_name(option.get("field"), f"{site}.field"),
            )
        )
    return Command(name=name, operation=operation, options=tuple(parsed))


def _read_surface(repo: Repo, policy: DocsPolicy) -> Surface | str:
    """The generated surface manifest, or why it could not be read."""
    if not repo.exists(policy.surface_manifest):
        return (
            f"the generated surface manifest `{policy.surface_manifest}` is absent. "
            f"Run `just docs-generate`: the documentation checks read this program's "
            f"command surface off it."
        )
    try:
        document = json.loads(repo.read(policy.surface_manifest))
    except json.JSONDecodeError as error:
        return f"the generated surface manifest `{policy.surface_manifest}` is not JSON: {error}"
    entries = document.get("commands") if isinstance(document, dict) else None
    if not isinstance(entries, list) or not entries:
        return f"the generated surface manifest `{policy.surface_manifest}` names no command"
    try:
        commands: dict[str, Command] = {}
        for index, entry in enumerate(entries):
            command = _command(entry, f"commands[{index}]")
            if command.name in commands:
                msg = f"commands repeats `{command.name}`"
                raise ValueError(msg)
            commands[command.name] = command
        globals_ = document.get("global_options", [])
        if not isinstance(globals_, list):
            msg = "global_options must be a list"
            raise ValueError(msg)
        options = {
            _name(option, f"global_options[{index}]") for index, option in enumerate(globals_)
        }
    except ValueError as error:
        return f"the generated surface manifest `{policy.surface_manifest}` is invalid: {error}"
    options.update(option.option for command in commands.values() for option in command.options)
    return Surface(
        commands=commands,
        operations=tuple(command.operation for command in commands.values() if command.operation),
        options=frozenset(options),
        fields=frozenset(
            option.field for command in commands.values() for option in command.options
        ),
    )


def _reference_vocabulary(repo: Repo, policy: DocsPolicy, surface: Surface) -> set[str]:
    """Every token that names something the reference documents own.

    A skill carrying one of these in backticks is carrying reference material:
    an option, a value a request takes, a command, or a field of something this
    system answers. The set is read off the generated surface manifest and the
    generated schema set rather than written here, so a vocabulary that grows
    grows this with it.
    """
    vocabulary = set(surface.options) | set(surface.fields) | set(surface.commands)
    vocabulary |= {option.lstrip("-") for option in surface.options}
    for member in schema_members(repo, policy.schema_directory):
        try:
            schema = json.loads(member.path.read_text(encoding="utf-8"))
        except json.JSONDecodeError:
            continue
        if isinstance(schema, dict) and isinstance(schema.get("properties"), dict):
            vocabulary |= set(schema["properties"])
    return vocabulary


def skill(repo: Repo) -> list[str]:
    """The committed skill is an Agent Skill, and its prose is short and restates nothing."""
    try:
        policy = docs_policy(repo)
    except PolicyValueError as error:
        return [str(error)]
    if not repo.exists(policy.skill):
        return [f"the committed skill `{policy.skill}` is absent"]

    try:
        split = skill_prose(repo.read(policy.skill))
    except UnclosedFrontmatterError:
        return [
            f"`{policy.skill}` opens a frontmatter block with `---` and no later line "
            f"closes it, so none of it is prose: close the block with a line that is "
            f"exactly `---`."
        ]
    findings = _frontmatter(policy.skill, split.frontmatter)
    text = split.prose
    if not text.startswith("# "):
        findings.append(
            f"`{policy.skill}`'s prose does not begin with a `# ` heading. What follows "
            f"the frontmatter is what every turn is sent, and it opens by saying what it is."
        )

    characters = len(text)
    lines = text.splitlines()
    if characters > policy.skill_max_characters:
        findings.append(
            f"`{policy.skill}`'s prose is {characters} characters, and the bound is "
            f"{policy.skill_max_characters}. It is sent as the system prompt of every "
            f"supervision turn, so every character of it is paid on every turn: move "
            f"what it says into a reference document and link to it."
        )
    if len(lines) > policy.skill_max_lines:
        findings.append(
            f"`{policy.skill}`'s prose is {len(lines)} lines, and the bound is "
            f"{policy.skill_max_lines}"
        )

    findings.extend(_reference_material(repo, policy, text, offset=split.offset))
    findings.extend(_skill_links(repo, policy, text))
    # Markers are matched over whitespace-normalized text, so a passage that
    # wraps at a different column is the same passage. What removing the passage
    # removes is the marker, which is what this is about.
    flowed = " ".join(text.split())
    findings.extend(
        f"`{policy.skill}` carries nothing saying {element.name}. That is the whole of "
        f"what the agent is given before it starts reading, so it cannot be left to a "
        f"document the skill links to. The passage carrying it is the one whose text "
        f"reads `{element.marker}`."
        for element in policy.elements
        if " ".join(element.marker.split()) not in flowed
    )
    return findings


def _frontmatter(where: str, frontmatter: str | None) -> list[str]:
    """The skill's frontmatter is a YAML mapping naming its directory and describing it.

    These are agentskills.io's own rules for a `SKILL.md`, and `gh skill
    install` reads the skill by them: a `name` that is not the directory's, or
    a `description` it cannot read, is a skill it will not install as this one.
    """
    if frontmatter is None:
        return [
            f"`{where}` does not open with a `---` frontmatter block. An Agent Skill "
            f"opens with one carrying its `name` and `description`."
        ]
    try:
        parsed = yaml.safe_load(frontmatter)
    except yaml.YAMLError as error:
        return [f"`{where}`'s frontmatter is not YAML: {error}"]
    if not isinstance(parsed, dict):
        return [
            f"`{where}`'s frontmatter is not a YAML mapping, so it carries no `name` and "
            f"no `description`"
        ]
    findings: list[str] = []
    directory = PurePosixPath(where).parent.name
    name = parsed.get("name")
    if not isinstance(name, str):
        findings.append(
            f"`{where}`'s frontmatter `name` is absent or not a string; it must be "
            f"`{directory}`, the name of the directory the skill is in"
        )
    else:
        if not SKILL_NAME.fullmatch(name):
            findings.append(
                f"`{where}`'s frontmatter `name` is `{name}`, which is not 1 to 64 "
                f"lowercase ASCII letters, digits and hyphens that neither open nor close "
                f"with a hyphen nor carry two in a row"
            )
        if name != directory:
            findings.append(
                f"`{where}`'s frontmatter `name` is `{name}`, and the directory the skill "
                f"is in is `{directory}`. An Agent Skill is named by its directory."
            )
    description = parsed.get("description")
    if not isinstance(description, str) or not description.strip():
        findings.append(
            f"`{where}`'s frontmatter `description` is absent or empty. It is what says "
            f"when the skill applies."
        )
    elif len(description) > SKILL_DESCRIPTION_MAX:
        findings.append(
            f"`{where}`'s frontmatter `description` is {len(description)} characters, and "
            f"an Agent Skill's may be at most {SKILL_DESCRIPTION_MAX}"
        )
    return findings


def _reference_material(repo: Repo, policy: DocsPolicy, text: str, *, offset: int = 0) -> list[str]:
    """Every piece of reference material the skill's prose carries, whatever its form.

    `offset` is how many lines of the file precede that prose, so every finding
    names the line of the file rather than of the prose.
    """
    surface = _read_surface(repo, policy)
    if isinstance(surface, str):
        return [surface]
    vocabulary = _reference_vocabulary(repo, policy, surface)

    findings: list[str] = []
    for number, line in enumerate(text.splitlines(), start=offset + 1):
        where = f"`{policy.skill}`:{number}"
        if line.startswith("```"):
            findings.append(
                f"{where} opens a fenced block. A worked example belongs in a reference "
                f"document, not in the skill."
            )
        if re.match(r"^(\t| {4,})\S", line):
            findings.append(
                f"{where} is an indented block, which is a worked example in another "
                f"form. It belongs in a reference document."
            )
        if len(TABLE_ROW.findall(line)) >= 1 and line.count("|") >= 2:
            findings.append(
                f"{where} is a table row. An argument table belongs in a reference document."
            )
        found = OPTION.findall(line)
        if found:
            findings.append(
                f"{where} names the option `{found[0]}`. An argument list belongs in a "
                f"reference document, whether it is written as a table, as bullets or as "
                f"prose."
            )
        if any(marker in line for marker in SCHEMA_PUNCTUATION) or ("{" in line and "}" in line):
            findings.append(
                f"{where} carries a schema or document fragment. The schemas are "
                f"generated into a reference document of their own."
            )
        named = [token for token in BACKTICKED.findall(line) if token in vocabulary]
        named.extend(token for token in COMPOUND.findall(line) if token in vocabulary)
        if named:
            findings.append(
                f"{where} names `{named[0]}`, which is part of the command surface or of "
                f"a shape this system answers. An argument list or an output description "
                f"belongs in a reference document."
            )
    return findings


def _skill_links(repo: Repo, policy: DocsPolicy, text: str) -> list[str]:
    """The skill links to every declared document, by a path an install keeps.

    Links are resolved **relative to the skill's own directory** rather than to
    the repository root, because that directory is the whole of what an install
    carries: `gh skill install` installs the skill's directory alone, and the
    server runs the agent from it. So a link here is a path inside that
    directory or it is nothing an agent can follow; whether one stays inside is
    `skill_directory`'s to hold, and this holds that each names a document there
    and that every declared document is reached.
    """
    beside = repo.path(policy.skill).parent
    findings: list[str] = []
    reached: set[Path] = set()
    for target in sorted(set(links_of(text))):
        path = _link_path(target)
        if path is None or target.startswith("#"):
            findings.append(
                f"`{policy.skill}` links to `{target}`, which is not a path inside the "
                f"skill's own directory. `gh skill install` installs that directory "
                f"alone, so a link to anything else is a dead link to an installed agent."
            )
            continue
        resolved = (beside / path).resolve()
        if not resolved.exists():
            findings.append(f"`{policy.skill}` links to `{target}`, and there is no such document")
            continue
        reached.add(resolved)
    findings.extend(
        f"`{policy.skill}` links to no declared reference document `{document.path}`. "
        f"Everything the skill does not say itself has to be reachable from it."
        for document in policy.documents
        if repo.path(document.path).resolve() not in reached
    )
    return findings


def _link_path(target: str) -> str | None:
    """The path one relative link names, or `None` for a link that names no path.

    A URL, a mail address and an absolute path name nothing relative to the
    document; a `#fragment` and a `?query` are not part of the path a link
    names, so they are dropped. A bare `#fragment` names the document itself,
    which is the empty path.
    """
    if target.startswith("/") or any(marker in target for marker in NOT_A_PATH):
        return None
    return target.split("#", 1)[0].split("?", 1)[0]


def _rendered_text(text: str) -> str:
    """One document with its fenced blocks and code spans taken out.

    What is inside either is shown rather than rendered, so a `[a](b)` there —
    a generated schema's description quoting a Rust intra-doc link, say — is no
    link any reader can follow, and holding it to a path would refuse a
    document for quoting something.
    """
    kept: list[str] = []
    fence: str | None = None
    for line in text.splitlines():
        stripped = line.lstrip()
        if fence is None and stripped.startswith(("```", "~~~")):
            fence = stripped[:3]
            continue
        if fence is not None:
            if stripped.startswith(fence):
                fence = None
            continue
        kept.append(CODE_SPAN.sub("", line))
    return "\n".join(kept)


def _relative_links(text: str) -> list[tuple[str, str]]:
    """Every link one document renders that names a path, with that path."""
    found: list[tuple[str, str]] = []
    for target in sorted(set(links_of(_rendered_text(text)))):
        path = _link_path(target)
        if path:
            found.append((target, path))
    return found


def link_symlinks(repo: Repo) -> list[str]:
    """No committed document links to anything through a directory symlink.

    GitHub does not follow a directory symlink when it resolves a relative link
    in a rendered document, so a link that reaches its target only by passing
    through one works in a checkout and is a 404 on the forge. The path is
    normalized the way the forge normalizes it — lexically, `..` cancelling the
    component before it — and every directory along it is read, so a symlinked
    directory anywhere between the document and the target is found. A link
    whose final target is itself a symlinked *file* is left alone: that is a
    different question, and it is not this one.
    """
    documents, findings = _documents(repo)
    root = repo.root
    for where, text in documents:
        directory = PurePosixPath(where).parent
        for target, path in _relative_links(text):
            joined = PurePosixPath(posixpath.normpath((directory / path).as_posix()))
            if not joined.parts or joined.parts[0] == "..":
                continue
            for depth in range(1, len(joined.parts)):
                through = PurePosixPath(*joined.parts[:depth])
                on_disk = root / through
                if on_disk.is_symlink() and on_disk.is_dir():
                    findings.append(
                        f"`{where}` links to `{target}` through `{through}`, which is a "
                        f"symlink to a directory. GitHub does not follow a directory "
                        f"symlink when it resolves a link, so the link is a 404 there: "
                        f"link to the directory the symlink points at instead."
                    )
                    break
    return findings


def skill_directory(repo: Repo) -> list[str]:
    """The skill's directory carries itself: no symlink, and no link that leaves it.

    `gh skill install` installs the skill's directory alone and drops every
    symlink in it, and the installed server runs the agent from beside the
    installed `SKILL.md`. So a symlink under that directory is a file an install
    does not carry, and a relative link from the skill's prose — or from any
    document under that directory — that resolves outside it, or to anything but
    a regular file inside it, is a link an installed agent cannot follow.
    """
    try:
        policy = docs_policy(repo)
    except PolicyValueError as error:
        return [str(error)]
    directory = repo.path(policy.skill).parent
    if not directory.is_dir():
        return [f"the skill's directory `{Path(policy.skill).parent.as_posix()}` is absent"]
    carried = (
        "`gh skill install` installs the skill's directory alone and drops every "
        "symlink in it, so an install would not carry"
    )
    findings: list[str] = []
    documents: list[Path] = []
    for current, directories, files in os.walk(directory, followlinks=False):
        here = Path(current)
        for name in sorted([*directories, *files]):
            path = here / name
            relative = path.relative_to(repo.root).as_posix()
            if path.is_symlink():
                findings.append(
                    f"`{relative}` is a symlink under the skill's directory. {carried} it."
                )
            elif name in files and name.endswith(".md"):
                documents.append(path)
    for document in sorted(documents):
        where = document.relative_to(repo.root).as_posix()
        try:
            text = document.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as unreadable:
            findings.append(
                f"`{where}` is under the skill's directory and unreadable: {unreadable}"
            )
            continue
        if document == repo.path(policy.skill):
            try:
                text = skill_prose(text).prose
            except UnclosedFrontmatterError:
                continue
        for target, path in _relative_links(text):
            resolved = Path(os.path.normpath(document.parent / path))
            inside = resolved.is_relative_to(directory)
            if inside and resolved.is_file() and not _through_symlink(directory, resolved):
                continue
            reason = (
                "which resolves outside the skill's directory"
                if not inside
                else "which is not a regular file inside the skill's directory"
            )
            findings.append(f"`{where}` links to `{target}`, {reason}. {carried} the link.")
    return findings


def _through_symlink(directory: Path, path: Path) -> bool:
    """Whether any component of `path` below `directory` is a symlink."""
    current = directory
    for part in path.relative_to(directory).parts:
        current /= part
        if current.is_symlink():
            return True
    return False


def _crate_dependencies(repo: Repo, crate: str) -> set[str]:
    """Every crate of this workspace one crate's manifest names as a dependency."""
    manifest = repo.path("crates") / crate / "Cargo.toml"
    if not manifest.is_file():
        return set()
    with manifest.open("rb") as handle:
        parsed = tomllib.load(handle)
    named: set[str] = set()
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        table = parsed.get(section)
        if isinstance(table, dict):
            named |= {name for name in table if name in repo.crate_names}
    return named


def reference(repo: Repo) -> list[str]:
    """Every declared document is there, says what it covers, and inventories the tree."""
    try:
        policy = docs_policy(repo)
    except PolicyValueError as error:
        return [str(error)]
    surface = _read_surface(repo, policy)
    if isinstance(surface, str):
        return [surface]

    declared_headings = {heading for document in policy.documents for heading in document.headings}
    findings: list[str] = []
    inventories = {
        "command-surface.md": _command_surface,
        "api-and-clients.md": _api_and_clients,
        "architecture.md": _architecture,
        "common-operations.md": _common_operations,
        "testing.md": _testing,
        "intervention-policy.md": _intervention_policy,
    }
    for document in policy.documents:
        if not repo.exists(document.path):
            findings.append(
                f"the declared reference document `{document.path}` is absent, and the "
                f"skill links to it"
            )
            continue
        text = repo.read(document.path)
        findings.extend(_document_frame(document, text, declared_headings))
        inventory = inventories.get(Path(document.path).name)
        if inventory is not None:
            findings.extend(inventory(repo, document.path, text, surface))
    return findings


def _document_frame(document: Document, text: str, declared_headings: set[str]) -> list[str]:
    """The headings a document owes, and an opening statement true of it."""
    findings: list[str] = []
    carried = headings_of(text)
    findings.extend(
        f"`{document.path}` does not carry the declared heading `## {heading}`"
        for heading in document.headings
        if heading not in carried
    )

    findings.extend(
        f"`{document.path}`'s `{entry}` entry says nothing. A complete inventory with "
        f"empty prose beside it is a list rather than a document."
        for entry in entries_of(text)
        if not entry_body(text, entry).strip()
    )

    said = opening_statement(text)
    if not said:
        return [
            *findings,
            f"`{document.path}` carries no opening coverage statement: it begins with its "
            f"first heading or with content rather than by saying what it covers",
        ]
    lowered = " ".join(said.split()).lower()
    findings.extend(
        f"`{document.path}` carries `## {heading}` and its opening statement does not say "
        f"it covers it"
        for heading in carried
        if " ".join(heading.split()).lower() not in lowered
    )
    findings.extend(
        f"`{document.path}` says it covers `{heading}`, and it carries no such section"
        for heading in sorted(declared_headings)
        if " ".join(heading.split()).lower() in lowered and heading not in carried
    )
    return findings


def _inventory(named: list[str], expected: list[str], where: str, thing: str) -> list[str]:
    """Hold one document's entries to the thing they inventory, in both directions."""
    findings = [
        f"`{where}` carries no entry for the {thing} `{entry}`"
        for entry in expected
        if entry not in named
    ]
    findings.extend(
        f"`{where}` carries an entry `{entry}`, and there is no such {thing}"
        for entry in named
        if entry not in expected
    )
    return findings


def _command_surface(repo: Repo, where: str, text: str, surface: Surface) -> list[str]:
    """One entry per command, each naming its arguments, its output and its failures."""
    section = section_of(text, "The commands")
    named = entries_of(section)
    findings = _inventory(named, list(surface.commands), where, "command")
    for name, command in surface.commands.items():
        if name not in named:
            continue
        body = entry_body(text, name)
        findings.extend(
            f"`{where}`'s `{name}` entry does not name the argument `{option.option}`, "
            f"which that command declares"
            for option in command.options
            if f"`{option.option}`" not in body
        )
        findings.extend(
            f"`{where}`'s `{name}` entry states no {label.strip('*.').lower()}"
            for label in COMMAND_ENTRY_LABELS
            if label not in body
        )
        if name in DOCUMENT_SHAPES:
            option, shape = DOCUMENT_SHAPES[name]
            findings.extend(
                _document_shape(repo, f"`{where}`'s `{name}` entry", body, option, shape)
            )
    return findings


def _shape_fields(repo: Repo, shape: str) -> tuple[set[str], set[str]] | str:
    """The fields one generated schema requires, and every field it declares."""
    policy = docs_policy(repo)
    found = sorted(repo.path(policy.schema_directory).glob(f"*/{shape}.json"))
    if not found:
        return f"the contracts generate no `{shape}` schema to read its fields off"
    invalid = f"`{found[0].relative_to(repo.root).as_posix()}` is not a readable object schema"
    try:
        schema = json.loads(found[0].read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError) as error:
        return f"{invalid}: {error}"
    match schema:
        case {"required": list(required), "properties": dict(properties)} if all(
            isinstance(field, str) for field in required
        ):
            return set(required), set(properties)
        case _:
            return f"{invalid}: expected `required` names and `properties`"


def _document_shape(repo: Repo, where: str, body: str, option: str, shape: str) -> list[str]:
    """An entry names a document's required fields and shows one whole, as its schema has them."""
    fields = _shape_fields(repo, shape)
    if isinstance(fields, str):
        return [fields]
    required, declared = fields
    findings: list[str] = []
    listed = MUST_CARRY.search(body)
    if listed is None:
        findings.append(
            f"{where} names no field its `{option}` must carry: say it `must carry` "
            f"{_spans(required)}, which `{shape}` requires"
        )
    else:
        named = set(FIELD_SPAN.findall(listed.group(1)))
        if named != required:
            findings.append(
                f"{where} says its `{option}` must carry {_spans(named)}, and `{shape}` "
                f"requires {_spans(required)}"
            )
    example = re.search(
        rf"^\$ printobserver \S+ .*{re.escape(option)} '([^']*)'", body, re.MULTILINE
    )
    if example is None:
        findings.append(f"{where} shows no whole command carrying `{option}`")
        return findings
    try:
        document = json.loads(example.group(1))
    except json.JSONDecodeError as error:
        return [*findings, f"{where}'s command carries a `{option}` that is not JSON: {error}"]
    if not isinstance(document, dict):
        return [*findings, f"{where}'s command carries a `{option}` that is not an object"]
    missing = required - set(document)
    if missing:
        findings.append(f"{where}'s command leaves out {_spans(missing)}, which `{shape}` requires")
    unknown = set(document) - declared
    if unknown:
        findings.append(
            f"{where}'s command carries {_spans(unknown)}, which `{shape}` does not declare"
        )
    return findings


def _spans(fields: Iterable[str]) -> str:
    """Field names, as a finding spells them."""
    named = sorted(fields)
    return ", ".join(f"`{field}`" for field in named) if named else "no field"


def _exported_methods(repo: Repo, client: str) -> list[str]:
    """Every method one Rust client crate exports."""
    sources = repo.path("crates") / client / "src"
    if not sources.is_dir():
        return []
    found: list[str] = []
    for path in sorted(sources.rglob("*.rs")):
        found.extend(
            re.findall(
                r"^\s*pub (?:const |async )*fn ([a-z_][a-z0-9_]*)",
                path.read_text(encoding="utf-8"),
                re.MULTILINE,
            )
        )
    return sorted(set(found))


def _api_and_clients(repo: Repo, where: str, text: str, surface: Surface) -> list[str]:
    """One entry per operation, and one entry per method every declared client exports."""
    findings = _inventory(
        entries_of(section_of(text, "The operations")),
        list(surface.operations),
        where,
        "operation",
    )
    clients = list(policy_string_list(policy_table(repo, "crates"), "clients", "crates"))
    section = section_of(text, "The clients")
    findings.extend(_inventory(entries_of(section), clients, where, "client"))
    for client in clients:
        body = entry_body(text, client)
        named = [line[5:].strip() for line in body.splitlines() if line.startswith("#### ")]
        findings.extend(
            _inventory(named, _exported_methods(repo, client), where, f"method of `{client}`")
        )
    return findings


def _architecture(repo: Repo, where: str, text: str, surface: Surface) -> list[str]:
    """One entry per crate, and a dependency direction the manifests agree with."""
    findings = _inventory(
        entries_of(section_of(text, "The crates")), repo.crate_names, where, "crate"
    )
    # The surface it says the agent works through is the one the command-surface
    # document inventories, rather than a surface it describes for itself.
    inventoried = next(
        (
            document.path
            for document in docs_policy(repo).documents
            if Path(document.path).name == "command-surface.md"
        ),
        "",
    )
    reaching = section_of(text, "Why the agent reaches this system the way an operator does")
    if inventoried and Path(inventoried).name not in reaching:
        findings.append(
            f"`{where}` says the agent reaches this system the way an operator does and "
            f"does not point at `{inventoried}`, which is the document that inventories "
            f"that surface"
        )
    core = policy_table(repo, "crates").get("core")
    if not isinstance(core, str):
        return [*findings, "`repo-policy.toml` declares no `crates.core`"]
    section = section_of(text, "Why core names no implementation crate")
    stated: set[str] | None = None
    for line in section.splitlines():
        if f"`{core}` depends" in line:
            stated = set()
        if stated is not None:
            stated |= {token for token in BACKTICKED.findall(line) if token in repo.crate_names}
            if line.strip().endswith("."):
                break
    if stated is None:
        return [
            *findings,
            f"`{where}` states no dependency direction for `{core}`: the section says why "
            f"the rule holds and never says what the rule is",
        ]
    stated.discard(core)
    actual = _crate_dependencies(repo, core)
    findings.extend(
        f"`{where}` says `{core}` depends on `{crate}`, and its manifest does not"
        for crate in sorted(stated - actual)
    )
    findings.extend(
        f"`{where}` omits `{crate}` from what `{core}` depends on, and its manifest names it"
        for crate in sorted(actual - stated)
    )
    findings.extend(_dependency_table(repo, where, section))
    return findings


def _table_rows(section: str) -> dict[str, set[str]]:
    """The crate rows of the one Markdown table a section carries.

    A row is a first cell naming one crate in backticks and a second cell
    naming, in backticks, the crates it may depend on; a second cell of `—`
    admits no crate. The header and the rule beneath it carry no backticked
    first cell, so they read as no row.
    """
    rows: dict[str, set[str]] = {}
    for line in section.splitlines():
        if not line.startswith("|"):
            continue
        cells = [cell.strip() for cell in line.strip().strip("|").split("|")]
        if len(cells) != 2:
            continue
        named = BACKTICKED.findall(cells[0])
        if len(named) != 1:
            continue
        rows[named[0]] = set(BACKTICKED.findall(cells[1]))
    return rows


def _dependency_table(repo: Repo, where: str, section: str) -> list[str]:
    """The document's dependency table is `repo-policy.toml`'s, row for row.

    The table is restated in prose so that a reader has it beside the reason
    for it; what keeps the restatement honest is this read, which holds every
    row — not only the supervision domain's — to `crates.may_depend_on`.
    """
    declared = policy_table(repo, "crates").get("may_depend_on")
    if not isinstance(declared, dict):
        return ["`repo-policy.toml` declares no `crates.may_depend_on` table"]
    rows = _table_rows(section)
    if not rows:
        return [
            f"`{where}` carries no dependency table in the section that says why core "
            f"names no implementation crate, and `repo-policy.toml` declares one"
        ]
    findings = [
        f"`{where}`'s dependency table has no row for `{crate}`, and `repo-policy.toml` "
        f"declares one"
        for crate in sorted(set(declared) - set(rows))
    ]
    findings.extend(
        f"`{where}`'s dependency table carries a row for `{crate}`, and `repo-policy.toml` "
        f"declares none"
        for crate in sorted(set(rows) - set(declared))
    )
    for crate in sorted(set(rows) & set(declared)):
        admitted = declared[crate]
        if not isinstance(admitted, list):
            continue
        if rows[crate] != {str(edge) for edge in admitted}:
            findings.append(
                f"`{where}`'s dependency table says `{crate}` may depend on "
                f"{_rendered(rows[crate])}, and `repo-policy.toml` admits "
                f"{_rendered(str(edge) for edge in admitted)}"
            )
    return findings


def _rendered(crates: Iterable[str]) -> str:
    """A set of crate names, as a finding spells them."""
    named = sorted(crates)
    return ", ".join(f"`{crate}`" for crate in named) if named else "no crate at all"


def _common_operations(repo: Repo, where: str, text: str, surface: Surface) -> list[str]:
    """One worked example per operation, each a sequence a reader can follow."""
    section = section_of(text, "The worked examples")
    named = entries_of(section)
    findings = _inventory(named, list(surface.operations), where, "operation")
    findings.extend(
        f"`{where}`'s `{operation}` entry carries no worked example a reader can follow"
        for operation in surface.operations
        if operation in named and "$ printobserver " not in entry_body(text, operation)
    )
    return findings


def _tier_schedules(repo: Repo) -> tuple[list[str], dict[str, str]]:
    """Every tier the configuration declares, and the cron each scheduled one runs on."""
    gate = policy_table(repo, "gate")
    tiers = list(policy_string_list(gate, "tiers", "gate"))
    schedules: dict[str, str] = {}
    # Discover non-gate tiers by their `tier` declaration so new policy tables
    # join the inventory without a second list here.
    for _, table in sorted(repo.policy.items()):
        if not isinstance(table, dict):
            continue
        tier = table.get("tier")
        if not isinstance(tier, str):
            continue
        tiers.append(tier)
        workflow = table.get("workflow")
        if not isinstance(workflow, str):
            continue
        from repo_checks.parsing import load_workflow

        triggers = load_workflow(repo.path(".github/workflows") / workflow).get("on")
        if not isinstance(triggers, dict) or "schedule" not in triggers:
            continue
        for entry in triggers["schedule"] or []:
            if isinstance(entry, dict) and isinstance(entry.get("cron"), str):
                schedules[tier] = entry["cron"]
    return tiers, schedules


def _testing(repo: Repo, where: str, text: str, surface: Surface) -> list[str]:
    """One entry per tier, and the committed schedule for every scheduled one."""
    tiers, schedules = _tier_schedules(repo)
    named = entries_of(text)
    findings = _inventory(named, tiers, where, "tier")
    for tier, cron in schedules.items():
        if tier not in named:
            continue
        body = entry_body(text, tier)
        if f"`{cron}`" not in body:
            findings.append(
                f"`{where}`'s `{tier}` entry does not give the schedule the committed "
                f"configuration gives that tier, which is the cron `{cron}`"
            )
    return findings


def _rejection_vocabulary(repo: Repo, policy: DocsPolicy) -> set[str] | str:
    """Every variant and field the contracts' rejection type declares.

    The schema set is keyed by type name across every declaring crate, so the
    file is looked for under whichever `schemas/<crate>/` the crate that
    declares the rejection checks it in under, rather than under one crate's
    directory named here: a type that moves to the domain that owns it moves
    its file, and this read follows it.
    """
    found = sorted(repo.path(policy.schema_directory).glob("*/RejectionReason.json"))
    if not found:
        return "the contracts generate no `RejectionReason` schema to read a rejection off"
    path = found[0]
    invalid = f"`{path.relative_to(repo.root).as_posix()}` is not a readable rejection schema"
    try:
        schema = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError) as error:
        return f"{invalid}: {error}"
    if not isinstance(schema, dict):
        return f"{invalid}: expected an object"
    arms = schema.get("oneOf")
    if not isinstance(arms, list) or not arms:
        return f"{invalid}: expected a non-empty `oneOf` array"
    named: set[str] = set()
    for arm in arms:
        match arm:
            case {"const": str(tag)}:
                named.add(tag)
            case {"const": _}:
                return f"{invalid}: a variant's `const` must be a string"
            case {"properties": dict(properties)} if properties:
                for tag, body in properties.items():
                    match body:
                        case {"properties": dict(fields)}:
                            named.add(tag)
                            named |= set(fields)
                        case {"properties": _}:
                            return f"{invalid}: `{tag}.properties` must be an object"
                        case dict():
                            named.add(tag)
                        case _:
                            return f"{invalid}: `{tag}` must be an object"
            case dict():
                return f"{invalid}: a variant must declare `const` or non-empty `properties`"
            case _:
                return f"{invalid}: each `oneOf` arm must be an object"
    return named


def _intervention_policy(repo: Repo, where: str, text: str, surface: Surface) -> list[str]:
    """Four statements, each held to the thing it describes rather than read as prose."""
    policy = docs_policy(repo)
    findings: list[str] = []

    bounds = section_of(text, "Where the bounds come from")
    named = [token for token in BACKTICKED.findall(bounds) if token.endswith(".rs")]
    reading = [
        source for source in named if repo.exists(source) and "SafetyEnvelope" in repo.read(source)
    ]
    if not reading:
        findings.append(
            f"`{where}` names no source the server reads the safety envelope from. Name "
            f"the file that reads it, so the claim is held to the tree."
        )

    vocabulary = _rejection_vocabulary(repo, policy)
    if isinstance(vocabulary, str):
        findings.append(vocabulary)
    else:
        section = section_of(text, "What a rejection carries")
        stated = set(BACKTICKED.findall(section))
        findings.extend(
            f"`{where}` says a rejection carries `{token}`, and the contracts' rejection "
            f"type declares no such thing"
            for token in sorted(stated - vocabulary)
        )
        findings.extend(
            f"`{where}` omits `{token}`, which the contracts' rejection type declares"
            for token in sorted(vocabulary - stated)
        )

    for heading in (
        "How a bounded intervention is restored",
        "What expiry does when no prior value was available",
    ):
        findings.extend(_asserted_by_a_test(repo, where, heading, section_of(text, heading)))
    return findings


def _test_names(repo: Repo) -> set[str]:
    """Every test function this repository's suites declare."""
    found: set[str] = set()
    for path in sorted(repo.root.rglob("*.rs")):
        if UNCOMMITTED_DIRECTORIES & set(path.relative_to(repo.root).parts):
            continue
        found |= set(
            re.findall(r"^\s*fn ([a-z_][a-z0-9_]*)\(", path.read_text(encoding="utf-8"), re.M)
        )
    return found


def _asserted_by_a_test(repo: Repo, where: str, heading: str, section: str) -> list[str]:
    """One stated behaviour names a journey of this repository that asserts it."""
    claimed = [token for token in BACKTICKED.findall(section) if TEST_NAME.fullmatch(token)]
    if not claimed:
        return [f"`{where}`'s `{heading}` states a behaviour and names no test asserting it"]
    declared = _test_names(repo)
    return [
        f"`{where}`'s `{heading}` names `{name}` as the test asserting it, and this "
        f"repository carries no such test"
        for name in claimed
        if name not in declared
    ]


def schema_document(repo: Repo) -> list[str]:
    """The generated schema document is what the types generate, over the whole set."""
    try:
        policy = docs_policy(repo)
    except PolicyValueError as error:
        return [str(error)]
    if not repo.exists(policy.schema_document):
        return [
            f"the generated schema document `{policy.schema_document}` is absent. Run "
            f"`just docs-generate`."
        ]

    members = schema_members(repo, policy.schema_directory)
    if not members:
        return [
            f"`{policy.schema_directory}` declares no schema at all, so the schema "
            f"document inventories nothing"
        ]
    text = repo.read(policy.schema_document)
    named = entries_of(text)
    findings = _inventory(
        named, [member.name for member in members], policy.schema_document, "schema-emitting type"
    )
    if text != schema_document_text(repo, policy):
        findings.append(
            f"`{policy.schema_document}` is not what the types generate. It is generated "
            f"rather than written: run `just docs-generate`."
        )
    return findings


def _documents(repo: Repo) -> tuple[list[tuple[str, str]], list[str]]:
    """Every markdown document this repository commits, with its text and what refused.

    Symbolic links are skipped: `CLAUDE.md` is a link to `AGENTS.md`, and a
    finding reported twice under two names reads as two problems.

    A file that is not readable UTF-8 is a finding rather than an exception out
    of the middle of the tier: a check that died on one document would say
    nothing about the rest, and what a reader needs is which document it was.
    """
    found: list[tuple[str, str]] = []
    findings: list[str] = []
    for path in sorted(repo.root.glob("**/*.md")):
        relative = path.relative_to(repo.root)
        if UNCOMMITTED_DIRECTORIES & set(relative.parts) or path.is_symlink():
            continue
        try:
            found.append((relative.as_posix(), path.read_text(encoding="utf-8")))
        except (OSError, UnicodeDecodeError) as unreadable:
            findings.append(
                f"{relative.as_posix()} is a document this repository commits and nothing here can "
                f"read: {unreadable}"
            )
    return found, findings


def platform_names(repo: Repo) -> list[str]:
    """No document names a platform, or gives one a service manager, the list does not.

    The supported-platform list is the one source of both, and a document is the
    one place a claim about a platform can go on reading true after the list
    moved under it: nothing installs a paragraph, so nobody meets the
    disagreement until they follow it. This is the mechanical half of keeping
    every document derived from that list.
    """
    from repo_checks.platforms import PLATFORM_ID_IN_TEXT, ServiceManager, supported

    try:
        declared = supported(repo)
    except MarkerBlockMissingError as error:
        return [str(error)]
    known = {platform.id: platform for platform in declared}

    documents, findings = _documents(repo)
    for where, text in documents:
        for number, line in enumerate(text.splitlines(), start=1):
            # Backticked or not: a claim about a platform is a claim whether or
            # not whoever wrote it quoted the name.
            named = PLATFORM_ID_IN_TEXT.findall(line)
            findings.extend(
                f"{where}:{number} names the platform `{token}`, which AGENTS.md's "
                f"supported-platform list does not carry; it names "
                f"{', '.join(f'`{one}`' for one in known) or 'nothing'}"
                for token in named
                if token not in known
            )
            stated = [
                manager.value
                for manager in ServiceManager
                if re.search(rf"(?<![\w-]){manager.value}(?![\w-])", line)
            ]
            # A line may name several managers — a sentence contrasting two is
            # right about both — so what is refused is a platform beside a set
            # of managers its own is not in, rather than a line with more than
            # one in it.
            findings.extend(
                f"{where}:{number} states {', '.join(f'`{one}`' for one in stated)} of the "
                f"platform `{token}`, and AGENTS.md's supported-platform list gives it "
                f"{' and '.join(f'`{one}`' for one in known[token].managers)}"
                for token in named
                if stated
                and token in known
                and not any(manager in stated for manager in known[token].managers)
            )
    return findings
