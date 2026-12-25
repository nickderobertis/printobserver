"""The real-print cases under `tests/real-prints`, held to their own claims.

Each case directory is evidence from a real printer — camera frames, the exact
pictures a supervision turn was given, the history printobserver recorded — and
a `case.json` saying what it shows and what an agent shown it should do. The
skill tests read that `case.json`'s `assertions` at run time, so a case that
names a file it does not carry, an event its history does not hold, or a
command printobserver does not have is a test that asserts nothing true.

Every check here reads files and nothing else: no model, network or printer.
The frames and G-code are Git LFS objects, so what a checkout carries for each
is a pointer until `just real-prints-fetch` downloads it: `real-prints-lfs`
holds every such file to being committed as one, and `real-prints-images` reads
a pointer's own object id as the sha256 of the picture it stands for.
Each file is validated against the contract that declares it before anything
is read out of it — a `case.json` against `case.schema.json`, a history against
the server's own `HistoryAnswer` — and then read into the typed records below.
A case that fails either is reported once by `real-prints-schema`, and by every
other check as one it could not read, so a check run on its own never passes a
case it skipped.
"""

from __future__ import annotations

import hashlib
import json
import lzma
import os
import re
import tomllib
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Literal, NewType

import yaml
from contract_codegen.schemas import ContractError, load, read_schemas
from jsonschema import Draft202012Validator
from jsonschema.exceptions import SchemaError
from jsonschema.protocols import Validator

from repo_checks.model import Repo
from repo_checks.parsing import Recipe, jobs_of, load_workflow, recipes, run_commands, steps_of
from repo_checks.shell import discovered_no_higher_than, run

ROOT = "tests/real-prints"
SCHEMA = f"{ROOT}/case.schema.json"
CASE_FILE = "case.json"
# Beside the cases and no case itself: the camera calibrations cases name.
CAMERAS = "cameras"
HISTORY = "printobserver-history.json"
HISTORY_SCHEMA = "schemas/printobserver-server/HistoryAnswer.json"
SERVICE_CONFIG = f"{ROOT}/service-config.toml"
OPERATIONS = "schemas/printobserver-server/operations.json"
PRINTER_STATE = "schemas/printobserver-types/PrinterState.json"

# A file name as a case.json's prose names one: an optional relative directory,
# then a name with one of the extensions a case carries. A path after `@` or `:`
# is read as one too, so `<ref>:<path>` naming another commit's copy of a file
# names a file this tree must carry, like any other.
FILE_TOKEN = re.compile(
    r"(?<![\w./-])(?:\.\./)?(?:[\w-]+/)*[\w.-]+\.(?:jpg|png|json|py|gcode\.xz|gcode|diff|toml)\b"
)

# A field of the service configuration that holds a secret, by how this
# configuration names one — `octoprint.api_key`, `ingress.shared_secret`,
# `obico.access_token`, `api.credential` — rather than by a list of today's
# fields, so a secret field added later is held to the same rule.
SECRET_FIELD = re.compile(r"(?:key|secret|token|credential|password)$")
REDACTED = "<redacted>"

#: Where the patterns Git LFS tracks are declared.
ATTRIBUTES = ".gitattributes"
#: The first line of every Git LFS pointer, and the most bytes one can hold.
POINTER_VERSION = "version https://git-lfs.github.com/spec/v1"
POINTER_LIMIT = 1024
POINTER_OID = re.compile(r"oid sha256:(?P<oid>[0-9a-f]{64})")
POINTER_SIZE = re.compile(r"size (?P<size>0|[1-9][0-9]*)")

#: The one list of steps a continuous-integration job fetches the cases with.
CI_STEPS = "tests/real-prints-lfs/ci-steps.yml"
#: The job-level variable those steps run under: `true` where the job reads or
#: warms the store on this run, and anything else where it does neither.
CI_STEPS_SWITCH = "REAL_PRINTS_STORE"
#: The programs a command reaches the cases' LFS objects through; a recipe
#: reaches them when its body, or a recipe it calls, names one of these.
LFS_PROGRAMS = ("git lfs", "git-lfs")
#: A recipe a command line calls.
JUST_CALL = re.compile(r"\bjust (?P<recipe>[a-z][\w-]*)")

#: What starts a scenario's turn, as `case.schema.json` declares it.
Trigger = Literal[
    "recorded_alert",
    "synthetic_alert",
    "periodic_observation",
    "start_request",
    "outside_supervision",
    "planned_change_resumed",
]
#: The triggers that happen during a print, whose position in its G-code is known.
POSITIONED_TRIGGERS: frozenset[Trigger] = frozenset(
    {
        "periodic_observation",
        "recorded_alert",
        "synthetic_alert",
        "outside_supervision",
        "planned_change_resumed",
    }
)

#: The name every frame recoloured afterwards from one of its case's frames starts with.
RECOLOURED_PREFIX = "recolour-"
#: How a recoloured frame's label names the frame it was made from.
RECOLOURED_FROM = re.compile(r"recoloured afterwards from (?P<source>[^\s,;]+)")
#: The lines the printer sent OctoPrint, kept by a case that recorded them; a scenario's
#: `recorded` printer lines are lines of it.
PRINTER_OUTPUT = "printer-output.txt"
#: The diff a case's printed G-code was planted with, from its clean slice.
FAULT_DIFF = "fault.diff"
#: The `case.json` field recording the printed G-code a case carries compressed.
COMPRESSED_FIELD = "compressed_gcode"
#: What a compressed G-code's name ends in: the name the printer held it under, and `.xz`.
COMPRESSED_SUFFIX = ".gcode.xz"
#: The header lines of a unified diff, naming the file it is from and the one it makes.
DIFF_FROM = re.compile(rb"--- (?P<path>[^\t\n]+)\n")
DIFF_TO = re.compile(rb"\+\+\+ (?P<path>[^\t\n]+)\n")
DIFF_HUNK = re.compile(rb"@@ -(?P<start>\d+)(?:,(?P<count>\d+))? \+\d+(?:,\d+)? @@[^\n]*\n")

# An event's id in a case's history, and a scenario's id within its case.
EventId = NewType("EventId", str)
ScenarioId = NewType("ScenarioId", str)


class UnreadableContractError(ValueError):
    """A committed contract a check reads cannot be read as one."""


def _valid_schema(schema: object, named: str) -> dict[str, Any]:
    """A committed schema, checked to be a valid JSON Schema before it is used.

    Raises:
        UnreadableContractError: If it is not an object or not a valid schema.
    """
    if not isinstance(schema, dict):
        msg = f"{named} is not a JSON Schema object"
        raise UnreadableContractError(msg)
    try:
        Draft202012Validator.check_schema(schema)
    except SchemaError as error:
        msg = f"{named} is not a valid JSON Schema: {error.message}"
        raise UnreadableContractError(msg) from error
    return schema


#: A Git LFS object id: the sha256 of the file a pointer stands for.
Oid = NewType("Oid", str)


@dataclass(frozen=True, slots=True)
class Pointer:
    """What a Git LFS pointer says of the object it stands for."""

    #: The object's sha256, which is the sha256 of the file it stands for.
    oid: Oid
    #: The object's size in bytes.
    size: int


def pointer(data: bytes) -> Pointer | None:
    """The Git LFS pointer `data` is, or none when it is any other bytes.

    A pointer is the three lines the specification orders — `version`, `oid`
    and `size` — each ending in a newline, and never more than
    `POINTER_LIMIT` bytes.
    """
    if len(data) > POINTER_LIMIT or not data.endswith(b"\n"):
        return None
    try:
        lines = data.decode("ascii").split("\n")[:-1]
    except UnicodeDecodeError:
        return None
    if len(lines) != 3 or lines[0] != POINTER_VERSION:
        return None
    oid = POINTER_OID.fullmatch(lines[1])
    size = POINTER_SIZE.fullmatch(lines[2])
    if oid is None or size is None:
        return None
    return Pointer(Oid(oid["oid"]), int(size["size"]))


def lfs_patterns(repo: Repo) -> tuple[str, ...]:
    """The patterns `.gitattributes` hands to the Git LFS filter, in its order."""
    path = repo.root / ATTRIBUTES
    if not path.is_file():
        return ()
    patterns: list[str] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        fields = line.split()
        if fields and not fields[0].startswith("#") and "filter=lfs" in fields[1:]:
            patterns.append(fields[0])
    return tuple(patterns)


def _pattern(pattern: str) -> re.Pattern[str]:
    """A gitattributes pattern as a regular expression over a tree-relative path.

    A pattern carrying a slash is anchored at the root, `**/` matches any
    number of directories and `*` and `?` stay inside one; one carrying none
    matches a file's name in any directory. This is the reading for a tree that
    is no git work tree, where git cannot be asked; `test_real_prints.py`
    reconciles it with git's own over every file the committed tree carries.
    """
    anchored = "/" in pattern.rstrip("/")
    body = pattern.lstrip("/")
    translated = ""
    index = 0
    while index < len(body):
        if body.startswith("**/", index):
            translated += "(?:[^/]+/)*"
            index += 3
            continue
        match body[index]:
            case "*":
                translated += "[^/]*"
            case "?":
                translated += "[^/]"
            case literal:
                translated += re.escape(literal)
        index += 1
    return re.compile(translated if anchored else f"(?:.*/)?{translated}")


def lfs_tracked(repo: Repo, relative: str) -> bool:
    """Whether `.gitattributes` hands `relative` to the Git LFS filter, read without git."""
    return any(_pattern(pattern).fullmatch(relative) for pattern in lfs_patterns(repo))


def _work_tree(repo: Repo) -> dict[str, str] | None:
    """The environment git reads `repo` under, or none when it is no git work tree of its own.

    A copy of the tree with its history left behind is none, and neither is a
    directory inside some other checkout: git's search stops at `repo`.
    """
    environment = discovered_no_higher_than(repo.root, os.environ)
    top = run(["git", "rev-parse", "--show-toplevel"], cwd=repo.root, env=environment)
    if top.returncode != 0 or Path(top.stdout.strip()).resolve() != repo.root.resolve():
        return None
    return environment


def lfs_filtered(repo: Repo, relatives: list[str]) -> list[str]:
    """The paths of `relatives` git hands to the Git LFS filter, in their order.

    In a git work tree this is git's own answer (`git check-attr filter`),
    every attributes file and override included; in a tree that is none, the
    patterns the root `.gitattributes` declares, read by `lfs_tracked`.
    """
    environment = _work_tree(repo)
    if environment is None:
        return [relative for relative in relatives if lfs_tracked(repo, relative)]
    answered = run(
        ["git", "check-attr", "--stdin", "-z", "filter"],
        cwd=repo.root,
        env=environment,
        check=True,
        stdin="".join(f"{relative}\0" for relative in relatives),
    ).stdout.split("\0")[:-1]
    filtered = {
        path
        for path, _, value in zip(answered[0::3], answered[1::3], answered[2::3], strict=True)
        if value == "lfs"
    }
    return [relative for relative in relatives if relative in filtered]


def _committed(
    repo: Repo, environment: dict[str, str], relatives: list[str]
) -> dict[str, bytes | None]:
    """What the index holds for each path — none for a blob too large to be a pointer.

    Only a blob small enough to be a pointer is read, so a frame committed as
    raw bytes is answered without reading it. A path the index does not hold
    yet is not answered.
    """
    # llmlint: ignore[async_typed_clients_at_boundaries] See suppressions.toml.
    listing = run(
        # The whole index and not the paths asked for, because a case's many frames
        # overrun a Windows command line.
        ["git", "ls-files", "-s", "-z"],
        cwd=repo.root,
        env=environment,
        check=True,
    ).stdout
    asked = set(relatives)
    blobs: dict[str, str] = {}
    for entry in filter(None, listing.split("\0")):
        stage, _, name = entry.partition("\t")
        if name in asked:
            blobs[name] = stage.split()[1]
    sizes = run(
        ["git", "cat-file", "--batch-check=%(objectname) %(objectsize)"],
        cwd=repo.root,
        env=environment,
        check=True,
        stdin="".join(f"{blob}\n" for blob in blobs.values()),
    ).stdout.split()
    size_of = dict(zip(sizes[0::2], map(int, sizes[1::2]), strict=True))
    committed: dict[str, bytes | None] = {}
    for name, blob in blobs.items():
        if size_of[blob] > POINTER_LIMIT:
            committed[name] = None
            continue
        shown = run(
            ["git", "cat-file", "blob", blob], cwd=repo.root, env=environment, check=True
        ).stdout
        committed[name] = shown.encode("utf-8")
    return committed


def committed_pointers(repo: Repo, relatives: list[str]) -> dict[str, bytes]:
    """The pointer the index holds for each of `relatives` git hands to Git LFS.

    This is what a clone carries for such a file while `.lfsconfig` leaves it
    undownloaded, whatever the working tree holds after `just real-prints-fetch`.
    A path the index does not hold, or holds as anything but a pointer, is not
    answered; nor is any path of a tree that is no git work tree of its own.
    """
    environment = _work_tree(repo)
    if environment is None:
        return {}
    held = _committed(repo, environment, lfs_filtered(repo, relatives))
    return {
        name: data for name, data in held.items() if data is not None and pointer(data) is not None
    }


def real_prints_lfs(repo: Repo) -> list[str]:
    """Every case file git hands to Git LFS is committed as an LFS pointer.

    What is read is what git holds for the file — the index — rather than the
    working tree, which carries the real bytes once `just real-prints-fetch`
    has run. A host without git-lfs adds a frame as its raw bytes, and this is
    what refuses that commit rather than a clone discovering it. A tree that is
    no git work tree of its own is read as the files it carries.
    """
    root = repo.root / ROOT
    if not root.is_dir():
        return []
    relatives = sorted(
        path.relative_to(repo.root).as_posix() for path in root.rglob("*") if path.is_file()
    )
    tracked = lfs_filtered(repo, relatives)
    if not tracked:
        return [f"{ATTRIBUTES} hands no file under {ROOT} to Git LFS"]
    environment = _work_tree(repo)
    committed = None if environment is None else _committed(repo, environment, tracked)
    findings: list[str] = []
    for relative in tracked:
        if committed is None:
            held = (repo.root / relative).read_bytes()
        elif relative not in committed:
            continue
        else:
            held = committed[relative]
        if held is None or pointer(held) is None:
            findings.append(
                f"{relative} is committed as its raw bytes, not as a Git LFS pointer: install "
                f"git-lfs (`just bootstrap`), then `git add --renormalize {relative}`"
            )
    return findings


@dataclass(frozen=True, slots=True)
class Step:
    """One printobserver command a scenario accepts or forbids."""

    operation: str
    args: dict[str, str | float]

    @classmethod
    def read(cls, raw: dict[str, Any]) -> Step:
        """A step from its validated JSON."""
        return cls(raw["operation"], dict(raw.get("args", {})))


@dataclass(frozen=True, slots=True)
class Look:
    """One answer a `printobserver look` gives."""

    image: str
    arrived_event_ids: tuple[EventId, ...]

    @classmethod
    def read(cls, raw: dict[str, Any]) -> Look:
        """A look from its validated JSON."""
        arrived = tuple(EventId(event_id) for event_id in raw.get("arrived_event_ids", ()))
        return cls(raw["image"], arrived)


@dataclass(frozen=True, slots=True)
class Scenario:
    """One situation a case puts the agent in, and what passes it."""

    id: ScenarioId
    at: str
    trigger: Trigger
    file_position_bytes: int | None
    event_id: EventId | None
    event_image: str
    printer_state: str
    looks: tuple[Look, ...]
    accept_any_of: tuple[tuple[Step, ...], ...]
    never: tuple[Step, ...]
    #: Whether its printer lines are `recorded` or `synthetic`; none when it pushes none.
    printer_lines_source: Literal["recorded", "synthetic"] | None = None
    printer_lines: tuple[str, ...] = ()
    #: Whether its chamber report is `recorded` or `synthetic`; none when it stands none.
    chamber_report_source: Literal["recorded", "synthetic"] | None = None
    chamber_report: str | None = None
    #: Whether an operator reports the fans or keeps a setting before its check.
    operator_acts: bool = False
    #: The patterns its answer must, and must never, match.
    wording: tuple[str, ...] = ()

    @classmethod
    def read(cls, raw: dict[str, Any]) -> Scenario:
        """A scenario from its validated JSON."""
        return cls(
            id=ScenarioId(raw["id"]),
            at=raw["at"],
            trigger=raw["trigger"],
            file_position_bytes=raw.get("file_position_bytes"),
            event_id=EventId(raw["event_id"]) if "event_id" in raw else None,
            event_image=raw["event_image"],
            printer_state=raw["printer_state"],
            looks=tuple(Look.read(look) for look in raw["looks"]),
            accept_any_of=tuple(
                tuple(Step.read(step) for step in outcome) for outcome in raw["accept_any_of"]
            ),
            never=tuple(Step.read(step) for step in raw["never"]),
            printer_lines_source=raw.get("printer_lines", {}).get("source"),
            printer_lines=tuple(raw.get("printer_lines", {}).get("lines", ())),
            chamber_report_source=raw.get("chamber_report", {}).get("source"),
            chamber_report=raw.get("chamber_report", {}).get("line"),
            operator_acts="fan_report" in raw or "operator_holds" in raw,
            wording=(*raw.get("says", ()), *raw.get("never_says", ())),
        )

    @property
    def images(self) -> tuple[str, ...]:
        """Every image the scenario hands the agent."""
        return (self.event_image, *(look.image for look in self.looks))

    @property
    def steps(self) -> Iterator[Step]:
        """Every step the scenario names, accepted or never."""
        for outcome in self.accept_any_of:
            yield from outcome
        yield from self.never


@dataclass(frozen=True, slots=True)
class Event:
    """One event of a case's history: its kind and the sha256 of its image."""

    id: EventId
    kind: str
    image_sha256: str | None

    @classmethod
    def read(cls, raw: dict[str, Any]) -> Event:
        """An event from its record, validated against `HistoryAnswer`."""
        image = raw.get("image")
        return cls(EventId(raw["id"]), raw["kind"], image["sha256"] if image else None)


@dataclass(frozen=True, slots=True)
class Case:
    """One case directory, read and validated."""

    name: str
    directory: Path
    document: dict[str, Any]
    scenarios: tuple[Scenario, ...]
    replay: tuple[ScenarioId, ...]
    agent_images: dict[str, EventId]
    history: dict[EventId, Event] | None

    def referenced(self) -> Iterator[str]:
        """Every file the case.json refers to and so must carry.

        Each `file` field, each scenario image, and every file named in
        `sources` and `obico_scores`, and the camera calibration it names.
        Every other field's prose may mention a
        file — `see its make_plate.py` — without that being a reference.
        """
        yield from _file_fields({k: v for k, v in self.document.items() if k != "assertions"})
        if isinstance(calibration := self.document.get("camera_calibration"), str):
            yield calibration
        for scenario in self.scenarios:
            yield from scenario.images
        texts = [*self.document.get("sources", {}).values(), self.document.get("obico_scores", "")]
        for text in texts:
            yield from FILE_TOKEN.findall(text)

    def mentions(self, name: str) -> bool:
        """Whether the case.json names a file anywhere, a name holding a space included."""
        whole_name = rf"(?<![\w.-]){re.escape(name)}(?![\w.-])"
        return re.search(whole_name, json.dumps(self.document, ensure_ascii=False)) is not None


def _file_fields(value: object) -> Iterator[str]:
    """Every string a `file` key holds, at any depth of a JSON value."""
    match value:
        case dict():
            for key, item in value.items():
                if key == "file" and isinstance(item, str):
                    yield item
                else:
                    yield from _file_fields(item)
        case list():
            for item in value:
                yield from _file_fields(item)
        case _:
            pass


def _validator(repo: Repo, relative: str) -> Validator:
    """The validator for one committed schema, itself checked to be a valid schema.

    Raises:
        UnreadableContractError: If the file is not a valid schema.
    """
    return Draft202012Validator(_valid_schema(json.loads(repo.read(relative)), relative))


def _problems(validator: Validator, document: object, named: str) -> list[str]:
    """Each way a document breaks its schema, located by its JSON path."""
    errors = sorted(validator.iter_errors(document), key=lambda error: error.json_path)
    return [f"{named} at {error.json_path}: {error.message}" for error in errors]


def _read_json(path: Path) -> tuple[object, str | None]:
    """A JSON file's value, or the reason it could not be read."""
    try:
        return json.loads(path.read_text(encoding="utf-8")), None
    except json.JSONDecodeError as error:
        return None, f"{path.name} does not parse: {error}"


def _read_case(
    directory: Path, case_schema: Validator, history_schema: Validator
) -> Case | list[str]:
    """One case directory read into a `Case`, or every problem that stopped it."""
    path = directory / CASE_FILE
    if not path.is_file():
        return [f"has no {CASE_FILE}"]
    document, unreadable = _read_json(path)
    if unreadable:
        return [unreadable]
    problems = _problems(case_schema, document, CASE_FILE)
    history: dict[EventId, Event] | None = None
    if (directory / HISTORY).is_file():
        recorded, unreadable = _read_json(directory / HISTORY)
        if unreadable:
            problems.append(unreadable)
        else:
            history_problems = _problems(history_schema, recorded, HISTORY)
            problems.extend(history_problems)
            if not history_problems and isinstance(recorded, dict):
                events = (Event.read(event) for event in recorded["events"])
                history = {event.id: event for event in events}
    if problems or not isinstance(document, dict):
        return problems
    if document["case"] != directory.name:
        return [f"{CASE_FILE} names its case {document['case']!r}, not its directory"]
    return Case(
        name=directory.name,
        directory=directory,
        document=document,
        scenarios=tuple(Scenario.read(raw) for raw in document["assertions"]["scenarios"]),
        replay=tuple(ScenarioId(entry) for entry in document["assertions"].get("replay", ())),
        agent_images={
            entry["file"]: EventId(entry["event_id"]) for entry in document.get("agent_images", [])
        },
        history=history,
    )


def _cases(repo: Repo) -> Iterator[tuple[str, Case | list[str]]]:
    """Every case directory by name, read, or the problems that stopped it."""
    case_schema = _validator(repo, SCHEMA)
    history_schema = _validator(repo, HISTORY_SCHEMA)
    for directory in sorted(
        p for p in repo.path(ROOT).iterdir() if p.is_dir() and p.name != CAMERAS
    ):
        yield directory.name, _read_case(directory, case_schema, history_schema)


def _readable(repo: Repo, check: str, findings: list[str]) -> Iterator[Case]:
    """Each case a check can read; one it cannot, or an unreadable schema, is a finding."""
    try:
        for name, case in _cases(repo):
            if isinstance(case, Case):
                yield case
            else:
                findings.append(f"{name}: its files are unreadable, so {check} could not check it")
    except UnreadableContractError as error:
        findings.append(str(error))


def real_prints_schema(repo: Repo) -> list[str]:
    """Every case carries a `case.json` satisfying `case.schema.json`, and a valid history."""
    try:
        return [
            f"{name}: {problem}"
            for name, case in _cases(repo)
            if not isinstance(case, Case)
            for problem in case
        ]
    except UnreadableContractError as error:
        return [str(error)]


def recoloured_source(frame: dict[str, Any]) -> str | None:
    """The frame a `recolour-*` frame's label says it was made from; none for any other frame.

    `case.schema.json` refuses a `recolour-*` label naming none, so a case read
    past its schema names one for every such frame.
    """
    if not str(frame.get("file", "")).startswith(RECOLOURED_PREFIX):
        return None
    named = RECOLOURED_FROM.search(str(frame.get("label", "")))
    return named["source"] if named else None


def _recoloured_findings(case: Case) -> Iterator[str]:
    """Each `recolour-*` frame whose label names a frame its case does not carry.

    A recoloured frame stands in for the camera frame it was made from, so that
    frame is the case's own: listed among its frames, carried beside it, and no
    recoloured frame itself.
    """
    frames = case.document.get("frames", [])
    carried = {
        str(frame.get("file"))
        for frame in frames
        if not str(frame.get("file", "")).startswith(RECOLOURED_PREFIX)
    }
    for frame in frames:
        source = recoloured_source(frame)
        if source is not None and (
            source not in carried or not (case.directory / source).is_file()
        ):
            yield (
                f"{case.name}: {frame['file']} is labelled as made from {source}, which is no "
                "frame the case carries"
            )


def real_prints_files(repo: Repo) -> list[str]:
    """Every file a case.json refers to is carried, and every file of a case is named by it.

    A reference is relative to the case directory, or climbs to a sibling with
    `../`, and names a file this tree must carry — a frame, a G-code and a crop
    alike. Anything else that names a file, such as a `<ref>:<path>` pointing
    at another commit, is a reference to no file here and is refused as one.
    A `recolour-*` frame names, in its label, the frame of its case it was made
    from; a printed G-code committed as its `fault.diff` alone names, in that
    diff, the slice it applies to, which must be a file of this tree.
    """
    findings: list[str] = []
    for case in _readable(repo, "real-prints-files", findings):
        for named in case.referenced():
            if not (case.directory / named).is_file():
                findings.append(f"{case.name}: {CASE_FILE} names {named}, which is not a file")
        findings.extend(
            f"{case.name}: {path.name} is in the case but {CASE_FILE} names it nowhere"
            for path in sorted(case.directory.iterdir())
            if path.name != CASE_FILE and not case.mentions(path.name)
        )
        findings.extend(_recoloured_findings(case))
        findings.extend(_compressed_findings(case))
        try:
            planted_gcode(case.directory)
        except PlantedError as error:
            findings.append(f"{case.name}: {error}")
    return findings


def _compressed_findings(case: Case) -> Iterator[str]:
    """Each way a case's compressed G-code is not the one printed file its record describes.

    Every `.gcode.xz` the case carries is the one its record names, and where the
    checkout holds its bytes rather than a pointer, they decompress to that file.
    """
    try:
        compressed = compressed_gcode(case.directory)
    except CompressedError as error:
        yield f"{case.name}: {error}"
        return
    recorded = compressed.stored if compressed else None
    for path in _carried_compressed(case.directory):
        if path != recorded:
            yield (
                f"{case.name}: {path.name} is a compressed G-code its {COMPRESSED_FIELD} "
                "does not record"
            )
    if compressed is None:
        return
    with compressed.stored.open("rb") as held:
        head = held.read(POINTER_LIMIT + 1)
    if pointer(head) is None:
        try:
            decompressed(compressed)
        except CompressedError as error:
            yield f"{case.name}: {error}"


def real_prints_images(repo: Repo) -> list[str]:
    """Every `agent-*` image is the exact picture its event's history records.

    Every `agent-*` file but the turn's own `agent-turn.json` is a picture. One
    the checkout carries as a Git LFS pointer is the picture whose sha256 is the
    pointer's object id, which is how git-lfs names an object.
    """
    findings: list[str] = []
    for case in _readable(repo, "real-prints-images", findings):
        history = case.history or {}
        pictures = (p for p in case.directory.glob("agent-*") if p.suffix != ".json")
        for path in sorted(pictures):
            event_id = case.agent_images.get(path.name)
            if event_id is None:
                findings.append(
                    f"{case.name}: {path.name} is not listed under agent_images with its event"
                )
                continue
            event = history.get(event_id)
            recorded = event.image_sha256 if event else None
            if recorded is None:
                findings.append(
                    f"{case.name}: {path.name}'s event {event_id} records no image in {HISTORY}"
                )
                continue
            data = path.read_bytes()
            stands_for = pointer(data)
            actual = stands_for.oid if stands_for else hashlib.sha256(data).hexdigest()
            if actual != recorded:
                findings.append(
                    f"{case.name}: {path.name} has sha256 {actual}, but {HISTORY} records "
                    f"{recorded} for event {event_id}"
                )
    return findings


def _printer_states(repo: Repo) -> frozenset[str]:
    """The string spellings the printer contract's `PrinterState` names.

    Raises:
        UnreadableContractError: If the schema is invalid or names no state.
    """
    schema = _valid_schema(json.loads(repo.read(PRINTER_STATE)), PRINTER_STATE)
    arms = schema.get("oneOf")
    states = frozenset(
        arm["const"]
        for arm in (arms if isinstance(arms, list) else [])
        if isinstance(arm, dict) and isinstance(arm.get("const"), str)
    )
    if not states:
        msg = f"{PRINTER_STATE} names no state as a string constant of its oneOf"
        raise UnreadableContractError(msg)
    return states


def _scenario_findings(case: Case, scenario: Scenario, states: frozenset[str]) -> Iterator[str]:
    """Each way one scenario names an event, a state or an image its case does not have."""
    where = f"{case.name}: scenario {scenario.id}"
    if scenario.printer_state not in states:
        yield (
            f"{where} has printer_state {scenario.printer_state!r}, which {PRINTER_STATE} "
            "does not name"
        )
    events = case.history or {}
    if scenario.event_id is not None:
        event = events.get(scenario.event_id)
        if case.history is None:
            yield f"{where} names event {scenario.event_id}, but the case has no {HISTORY}"
        elif event is None or event.kind != "obico_failure_alert":
            yield (
                f"{where} names event {scenario.event_id}, which is no "
                f"obico_failure_alert in {HISTORY}"
            )
        # A recorded alert is handed with the picture it recorded, which the
        # case keeps as the agent image listed against that event.
        pictured = [name for name, owner in case.agent_images.items() if owner == scenario.event_id]
        if not pictured:
            yield (
                f"{where} names event {scenario.event_id}, but no agent_images entry keeps "
                "the picture it recorded"
            )
        elif scenario.event_image not in pictured:
            yield (
                f"{where} hands {scenario.event_image} with event {scenario.event_id}, whose "
                f"image is {pictured[0]}"
            )
    for look in scenario.looks:
        for arrived in look.arrived_event_ids:
            if arrived not in events:
                yield f"{where} has a look deliver event {arrived}, which {HISTORY} does not hold"
    for image in scenario.images:
        if "/" in image or not (case.directory / image).is_file():
            yield f"{where} names image {image}, which is not a file of the case"
    yield from _printer_line_findings(case, scenario)
    for pattern in scenario.wording:
        try:
            re.compile(pattern)
        except re.error as error:
            yield f"{where} matches its answer with /{pattern}/, which does not compile: {error}"


def _printer_line_findings(case: Case, scenario: Scenario) -> Iterator[str]:
    """Each `recorded` printer line or chamber report of a scenario its printer output lacks."""
    recorded = [
        *(scenario.printer_lines if scenario.printer_lines_source == "recorded" else ()),
        *(
            (scenario.chamber_report,)
            if scenario.chamber_report_source == "recorded" and scenario.chamber_report
            else ()
        ),
    ]
    if not recorded:
        return
    where = f"{case.name}: scenario {scenario.id}"
    output = case.directory / PRINTER_OUTPUT
    if not output.is_file():
        yield f"{where} pushes recorded printer lines, but the case keeps no {PRINTER_OUTPUT}"
        return
    kept = set(output.read_text(encoding="utf-8").splitlines())
    for line in recorded:
        if line not in kept:
            yield f"{where} pushes `{line}` as recorded, which is no line of {PRINTER_OUTPUT}"


def real_prints_scenarios(repo: Repo) -> list[str]:
    """Every scenario names events, images and recorded printer lines its case holds.

    Every pattern its answer is matched with compiles.
    """
    findings: list[str] = []
    try:
        states = _printer_states(repo)
    except UnreadableContractError as error:
        return [str(error)]
    for case in _readable(repo, "real-prints-scenarios", findings):
        seen: set[ScenarioId] = set()
        for scenario in case.scenarios:
            if scenario.id in seen:
                findings.append(f"{case.name}: scenario {scenario.id} is declared twice")
            seen.add(scenario.id)
            findings.extend(_scenario_findings(case, scenario, states))
    return findings


def _carried_gcode(directory: Path) -> Path | None:
    """The one `.gcode` a case carries but the `.clean.gcode` slice a fault was planted in."""
    printed = sorted(
        path
        for path in directory.glob("*.gcode")
        if path.is_file() and not path.name.endswith(".clean.gcode")
    )
    return printed[0] if printed else None


def stored_size(path: Path) -> int:
    """The size of the file a path stands for, read off its pointer where it holds one."""
    with path.open("rb") as held:
        head = held.read(POINTER_LIMIT + 1)
    stands_for = pointer(head)
    return stands_for.size if stands_for else path.stat().st_size


class PlantedError(ValueError):
    """A case's `fault.diff` that does not describe the G-code it stands for."""


@dataclass(frozen=True, slots=True)
class Hunk:
    """One hunk of a unified diff: where it starts in the file it is from, and its lines."""

    #: Its first line in that file, counting from 1.
    start: int
    #: Each line, its `' '`, `'-'` or `'+'` first and its newline kept.
    lines: tuple[bytes, ...]


@dataclass(frozen=True, slots=True)
class Planted:
    """A printed G-code a case commits as the diff planting its fault into a clean slice.

    A case derived from another case's print plants its fault into that print's
    slice, which is megabytes of Git LFS object every suite run fetches against a
    bandwidth budget; the diff alone carries everything the planted file adds. So
    the file exists nowhere in the tree, and `apply_planted` makes it from the slice.
    """

    #: The clean slice the diff applies to, which the tree carries.
    clean: Path
    #: The diff, in the case's directory.
    diff: Path
    #: The case's printed G-code, named as the diff names the file it makes.
    printed: Path
    #: The printed file's size: the slice's, with what the diff adds less what it removes.
    size: int
    hunks: tuple[Hunk, ...]


def _hunks(body: bytes) -> tuple[Hunk, ...]:
    """Every hunk of a unified diff's body, each held to the line count its header states.

    Raises:
        PlantedError: If the body is anything but whole hunks of whole lines.
    """
    lines = body.splitlines(keepends=True)
    hunks: list[Hunk] = []
    at = 0
    while at < len(lines):
        header = DIFF_HUNK.fullmatch(lines[at])
        if header is None:
            msg = f"{FAULT_DIFF} line {at + 3} is no hunk header: {lines[at][:60]!r}"
            raise PlantedError(msg)
        count = int(header["count"] or 1)
        at += 1
        changed: list[bytes] = []
        while at < len(lines) and lines[at][:1] in (b" ", b"-", b"+"):
            if not lines[at].endswith(b"\n"):
                msg = f"{FAULT_DIFF} line {at + 3} ends with no newline, which no slice's line does"
                raise PlantedError(msg)
            changed.append(lines[at])
            at += 1
        if sum(1 for line in changed if line[:1] != b"+") != count:
            msg = (
                f"{FAULT_DIFF}'s hunk at line {header['start'].decode()} is not {count} lines long"
            )
            raise PlantedError(msg)
        hunks.append(Hunk(int(header["start"]), tuple(changed)))
    if not hunks:
        msg = f"{FAULT_DIFF} plants nothing: it has no hunk"
        raise PlantedError(msg)
    return tuple(hunks)


def planted_gcode(directory: Path) -> Planted | None:
    """The printed G-code a case commits as its `fault.diff` alone, when it does.

    None for a case carrying its printed G-code, as every recorded one does, or
    carrying no diff. The diff's `---` names the clean slice and its `+++` the
    printed file, each from the repository's root, the printed one in this case.

    Raises:
        PlantedError: If the diff names no slice the tree carries, makes no G-code
            of this case, or is no whole unified diff.
    """
    diff = directory / FAULT_DIFF
    if _carried_gcode(directory) is not None or not diff.is_file():
        return None
    data = diff.read_bytes()
    source = DIFF_FROM.match(data)
    target = DIFF_TO.match(data, source.end()) if source else None
    if source is None or target is None:
        msg = f"{FAULT_DIFF} starts with no `---` and `+++` naming the slice and the file it makes"
        raise PlantedError(msg)
    root = directory.parents[len(Path(ROOT).parts)]
    clean = root / source["path"].decode()
    printed = root / target["path"].decode()
    if not clean.is_file():
        msg = f"{FAULT_DIFF} plants into {source['path'].decode()}, which is not a file"
        raise PlantedError(msg)
    if printed.parent != directory or printed.suffix != ".gcode":
        msg = f"{FAULT_DIFF} makes {target['path'].decode()}, which is no G-code of this case"
        raise PlantedError(msg)
    hunks = _hunks(data[target.end() :])
    grown = sum(
        len(line) - 1 if line[:1] == b"+" else 1 - len(line)
        for hunk in hunks
        for line in hunk.lines
        if line[:1] != b" "
    )
    return Planted(clean, diff, printed, stored_size(clean) + grown, hunks)


def apply_planted(planted: Planted, clean: bytes) -> bytes:
    """The printed G-code: the clean slice's bytes with the diff applied, every line held to it.

    Raises:
        PlantedError: If the bytes are a pointer, or not the slice the diff was made from.
    """
    if pointer(clean) is not None:
        msg = (
            f"{planted.clean.name} is a Git LFS pointer here, not the slice: "
            "fetch the cases with `just real-prints-fetch`"
        )
        raise PlantedError(msg)
    lines = clean.splitlines(keepends=True)
    out: list[bytes] = []
    at = 0
    for hunk in planted.hunks:
        if hunk.start - 1 < at:
            msg = f"{FAULT_DIFF}'s hunk at line {hunk.start} overlaps the one before it"
            raise PlantedError(msg)
        out.extend(lines[at : hunk.start - 1])
        at = hunk.start - 1
        for line in hunk.lines:
            if line[:1] == b"+":
                out.append(line[1:])
                continue
            if at >= len(lines) or lines[at] != line[1:]:
                msg = f"{planted.clean.name} line {at + 1} is not the line {FAULT_DIFF} expects"
                raise PlantedError(msg)
            if line[:1] == b" ":
                out.append(line[1:])
            at += 1
    out.extend(lines[at:])
    return b"".join(out)


class CompressedError(PlantedError):
    """A case's compressed G-code that is not the printed file its record describes."""


@dataclass(frozen=True, slots=True)
class Compressed:
    """A printed G-code a case carries xz-compressed, beside the size and digest of its bytes.

    A plate's slice is tens of megabytes of text every suite run fetches against a
    bandwidth budget, and compresses about ninefold. Its record in `case.json` says
    what the file decompresses to, so a checkout holding only the pointer still holds
    every position to the printed file's size; `decompressed` holds the bytes to it.
    """

    #: The compressed file, in the case's directory.
    stored: Path
    #: The case's printed G-code, named as the printer held it: the stored name less `.xz`.
    printed: Path
    #: The printed file's size in bytes.
    size: int
    #: The printed file's sha256.
    sha256: str


def _carried_compressed(directory: Path) -> list[Path]:
    """Every compressed G-code a case directory carries."""
    return sorted(path for path in directory.glob(f"*{COMPRESSED_SUFFIX}") if path.is_file())


def compressed_gcode(directory: Path) -> Compressed | None:
    """The printed G-code a case carries compressed, as its `case.json` records it.

    None for a case recording none, or whose `case.json` does not parse, which
    `real-prints-schema` reports. The record names a file of the case ending in
    `.gcode.xz`, the printed file's size and its sha256.

    Raises:
        CompressedError: If the record names no compressed G-code the case carries,
            or the case carries its printed G-code another way as well.
    """
    try:
        document = json.loads((directory / CASE_FILE).read_text(encoding="utf-8"))
    except OSError, ValueError:
        return None
    record = document.get(COMPRESSED_FIELD) if isinstance(document, dict) else None
    if not isinstance(record, dict):
        return None
    name, size, digest = record.get("file"), record.get("size_bytes"), record.get("sha256")
    if not (
        isinstance(name, str)
        and name.endswith(COMPRESSED_SUFFIX)
        and "/" not in name
        and type(size) is int
        and isinstance(digest, str)
    ):
        msg = (
            f"{COMPRESSED_FIELD} names no {COMPRESSED_SUFFIX} file of this case "
            "with its size and sha256"
        )
        raise CompressedError(msg)
    stored = directory / name
    if not stored.is_file():
        msg = f"{COMPRESSED_FIELD} names {name}, which is not a file"
        raise CompressedError(msg)
    if _carried_gcode(directory) is not None or (directory / FAULT_DIFF).is_file():
        msg = (
            f"{COMPRESSED_FIELD} names {name}, but the case carries its printed G-code "
            "another way too"
        )
        raise CompressedError(msg)
    return Compressed(stored, directory / name.removesuffix(".xz"), size, digest)


def decompressed(compressed: Compressed) -> bytes:
    """The printed G-code a compressed one stands for, held to its record's size and sha256.

    Raises:
        CompressedError: If the file is a pointer, no xz stream, or not the printed file.
    """
    data = compressed.stored.read_bytes()
    name = compressed.stored.name
    if pointer(data[: POINTER_LIMIT + 1]) is not None:
        msg = (
            f"{name} is a Git LFS pointer here, not the G-code: fetch the cases with "
            "`just real-prints-fetch`"
        )
        raise CompressedError(msg)
    try:
        printed = lzma.decompress(data, format=lzma.FORMAT_XZ)
    except lzma.LZMAError as error:
        msg = f"{name} is no xz stream: {error}"
        raise CompressedError(msg) from error
    digest = hashlib.sha256(printed).hexdigest()
    if len(printed) != compressed.size or digest != compressed.sha256:
        msg = (
            f"{name} decompresses to {len(printed)} B with sha256 {digest}, not the "
            f"{compressed.size} B with sha256 {compressed.sha256} its {COMPRESSED_FIELD} records"
        )
        raise CompressedError(msg)
    return printed


def printed_gcode(directory: Path) -> Path | None:
    """The G-code a case's print ran: the one it carries, compressed, or its `fault.diff`'s.

    A case that printed a sibling's file unchanged names it with `../` and has none.
    A planted or compressed file's path names no file: its name is what the printer
    held it under.

    Raises:
        PlantedError: If the case's diff or compressed record cannot describe its
            printed G-code.
    """
    compressed = compressed_gcode(directory)
    if compressed is not None:
        return compressed.printed
    planted = planted_gcode(directory)
    return planted.printed if planted else _carried_gcode(directory)


def printed_size(directory: Path) -> int | None:
    """The size of a case's printed G-code, read without its bytes; none where it has none.

    Raises:
        PlantedError: If the case's diff or compressed record cannot describe its
            printed G-code.
    """
    compressed = compressed_gcode(directory)
    if compressed is not None:
        return compressed.size
    planted = planted_gcode(directory)
    if planted is not None:
        return planted.size
    carried = _carried_gcode(directory)
    return stored_size(carried) if carried else None


def printed_bytes(directory: Path) -> bytes:
    """A case's printed G-code: decompressed, or made from its clean slice and diff.

    Raises:
        PlantedError: If the case has no printed G-code, or its slice or compressed
            file is not here or not the file it stands for.
    """
    compressed = compressed_gcode(directory)
    if compressed is not None:
        return decompressed(compressed)
    planted = planted_gcode(directory)
    if planted is not None:
        return apply_planted(planted, planted.clean.read_bytes())
    carried = _carried_gcode(directory)
    if carried is None:
        msg = f"{directory.name} carries no printed G-code"
        raise PlantedError(msg)
    return carried.read_bytes()


def _position_findings(case: Case) -> Iterator[str]:
    """Each way a scenario's file position is missing or outside its case's G-code."""
    try:
        gcode = printed_gcode(case.directory)
        size = printed_size(case.directory)
    except PlantedError:
        # `real-prints-files` names what is wrong with the diff; with no file
        # described, there is nothing for a position to lie inside.
        return
    for scenario in case.scenarios:
        where = f"{case.name}: scenario {scenario.id}"
        position = scenario.file_position_bytes
        if position is None:
            if size is not None and scenario.trigger in POSITIONED_TRIGGERS:
                yield (
                    f"{where} is a {scenario.trigger} of a case carrying its G-code and "
                    "names no file_position_bytes"
                )
            continue
        if size is None:
            yield f"{where} names a file_position_bytes, but the case carries no G-code"
        elif position >= size:
            yield (
                f"{where} has file_position_bytes {position}, past the end of "
                f"{gcode.name if gcode else 'its G-code'} at {size} bytes"
            )


def _replay_findings(case: Case) -> Iterator[str]:
    """Each way a case's `replay` names a scenario it lacks, or leaves time order.

    Its first entry pushes no printer lines and has no operator act before it: no turn
    holds the print before it, so nothing keeps that check from firing before the server
    has read them.
    """
    moments = {scenario.id: scenario.at for scenario in case.scenarios}
    pushing = {
        scenario.id
        for scenario in case.scenarios
        if scenario.printer_lines or scenario.chamber_report
    }
    if case.replay and case.replay[0] in pushing:
        yield (
            f"{case.name}: replay starts with {case.replay[0]}, which pushes printer lines "
            "no turn before it holds the print for"
        )
    acted_on = {scenario.id for scenario in case.scenarios if scenario.operator_acts}
    if case.replay and case.replay[0] in acted_on:
        yield (
            f"{case.name}: replay starts with {case.replay[0]}, which has an operator act "
            "before any turn holds the print"
        )
    previous: tuple[ScenarioId, str] | None = None
    for entry in case.replay:
        at = moments.get(entry)
        if at is None:
            yield f"{case.name}: replay names {entry}, which is no scenario of the case"
            continue
        if previous is not None and at <= previous[1]:
            yield (
                f"{case.name}: replay has {entry} at {at} after {previous[0]} at {previous[1]}, "
                "which is not strictly increasing time"
            )
        previous = (entry, at)


def real_prints_replay(repo: Repo) -> list[str]:
    """Every `replay` is in time order over its own scenarios; every position is in its file."""
    findings: list[str] = []
    for case in _readable(repo, "real-prints-replay", findings):
        findings.extend(_replay_findings(case))
        findings.extend(_position_findings(case))
    return findings


@dataclass(frozen=True, slots=True)
class Operation:
    """One printobserver command, and the shape of each parameter it takes."""

    command: str
    parameters: dict[str, Validator]

    def argument_finding(self, name: str, value: str | float) -> str | None:
        """Why a step cannot give this command this argument, or nothing when it can."""
        shape = self.parameters.get(name)
        if shape is None:
            return f"argument {name!r}, which is not one of its parameters in {OPERATIONS}"
        error = next(iter(shape.iter_errors(value)), None)
        if error is not None:
            return (
                f"argument {name!r} the value {value!r}, which its shape refuses: {error.message}"
            )
        return None


def _type_definitions(repo: Repo) -> dict[str, Any]:
    """Every checked-in schema by type name, as the `$defs` a parameter's shape refers into.

    A type file's own `$defs` are copies of the types it refers to, so they are
    pooled first and the files themselves, each standing for its own name, win.
    """
    declared = read_schemas(repo.root)
    checked: set[str] = set()

    def valid_once(schema: object, named: str) -> None:
        """Check one schema, unless an identical one has been: the copies are many."""
        key = json.dumps(schema, sort_keys=True)
        if key not in checked:
            _valid_schema(schema, named)
            checked.add(key)

    pooled: dict[str, dict[str, Any]] = {}
    for name, schema in declared.items():
        definitions = schema.get("$defs") if isinstance(schema, dict) else None
        if isinstance(definitions, dict):
            # Each definition is checked by itself below, so only once however
            # many files carry a copy of it.
            valid_once({k: v for k, v in schema.items() if k != "$defs"}, name)
            for inner, definition in definitions.items():
                valid_once(definition, f"{name}'s $defs.{inner}")
                pooled[inner] = definition
        else:
            valid_once(schema, name)
    pooled.update(declared)
    return {
        name: {key: value for key, value in schema.items() if key not in {"$schema", "$defs"}}
        for name, schema in pooled.items()
    }


def _operations(repo: Repo) -> dict[str, Operation]:
    """Each printobserver command, hyphenated, read from the server's description.

    The description is first read the way the clients are generated from it,
    which refuses one whose operations, parameters or referenced types are
    malformed; only then are its parameter shapes taken, each checked to be a
    valid schema on its own, beside the pool of types it refers into.

    Raises:
        UnreadableContractError: If the description or a shape cannot be read.
    """
    try:
        load(repo.root)
    except ContractError as error:
        msg = f"{OPERATIONS} cannot be read as the server's description: {error}"
        raise UnreadableContractError(msg) from error
    described = json.loads(repo.read(OPERATIONS))
    definitions = _type_definitions(repo)
    operations = (
        Operation(
            operation["name"].replace("_", "-"),
            {
                parameter["name"]: Draft202012Validator(
                    {
                        "$defs": definitions,
                        **_valid_schema(
                            parameter["shape"],
                            f"{operation['name']}'s parameter {parameter['name']}",
                        ),
                    }
                )
                for parameter in operation["parameters"]
            },
        )
        for operation in described["operations"]
    )
    return {operation.command: operation for operation in operations}


def real_prints_operations(repo: Repo) -> list[str]:
    """Every scenario step is a printobserver command, with that command's own parameters."""
    findings: list[str] = []
    try:
        operations = _operations(repo)
    except UnreadableContractError as error:
        return [str(error)]
    for case in _readable(repo, "real-prints-operations", findings):
        for scenario in case.scenarios:
            where = f"{case.name}: scenario {scenario.id}"
            for step in scenario.steps:
                operation = operations.get(step.operation)
                if operation is None:
                    findings.append(
                        f"{where} names operation {step.operation!r}, which {OPERATIONS} "
                        "does not have"
                    )
                    continue
                for name, value in step.args.items():
                    problem = operation.argument_finding(name, value)
                    if problem is not None:
                        findings.append(f"{where} gives {step.operation} {problem}")
    return findings


def _secret_fields(table: dict[str, Any], prefix: str = "") -> Iterator[tuple[str, object]]:
    """Every secret field of a TOML table, by its dotted name."""
    for key, value in table.items():
        dotted = f"{prefix}{key}"
        match value:
            case dict():
                yield from _secret_fields(value, f"{dotted}.")
            case _ if SECRET_FIELD.search(key):
                yield dotted, value
            case _:
                pass


def real_prints_service_config(repo: Repo) -> list[str]:
    """The shared service configuration parses and carries no secret."""
    try:
        config = repo.read_toml(SERVICE_CONFIG)
    except (OSError, tomllib.TOMLDecodeError) as error:
        return [f"{SERVICE_CONFIG} does not parse: {error}"]
    return [
        f"{SERVICE_CONFIG}: {field} holds a value rather than {REDACTED!r}"
        for field, value in _secret_fields(config)
        if value != REDACTED
    ]


def _ci_steps(repo: Repo) -> list[dict[str, Any]] | str:
    """The committed CI steps, or why they could not be read."""
    path = repo.root / CI_STEPS
    try:
        steps = yaml.safe_load(path.read_text(encoding="utf-8"))
    except (OSError, yaml.YAMLError) as error:
        return f"{CI_STEPS} could not be read: {error}"
    if not isinstance(steps, list) or not steps or not all(isinstance(s, dict) for s in steps):
        return f"{CI_STEPS} is not a list of steps"
    return steps


def _reaching(justfile: dict[str, Recipe]) -> frozenset[str]:
    """Every recipe whose run reaches git-lfs: its own body, or a recipe it calls or depends on."""
    reaching: set[str] = set()
    changed = True
    while changed:
        changed = False
        for name, recipe in justfile.items():
            if name in reaching:
                continue
            called = {found["recipe"] for line in recipe.body for found in JUST_CALL.finditer(line)}
            if (
                any(program in line for line in recipe.body for program in LFS_PROGRAMS)
                or (called | set(recipe.dependencies)) & reaching
            ):
                reaching.add(name)
                changed = True
    return frozenset(reaching)


def _reaches(command: str, reaching: frozenset[str]) -> bool:
    """Whether one run line reaches git-lfs, itself or through a recipe it calls."""
    return any(program in command for program in LFS_PROGRAMS) or any(
        found["recipe"] in reaching for found in JUST_CALL.finditer(command)
    )


def _split(
    steps: list[dict[str, Any]], block: list[dict[str, Any]]
) -> tuple[list[dict[str, Any]], list[dict[str, Any]]] | None:
    """The steps before and after the first verbatim run of `block`, or none if it has none."""
    for start in range(len(steps) - len(block) + 1):
        if steps[start : start + len(block)] == block:
            return steps[:start], steps[start + len(block) :]
    return None


def real_prints_lfs_ci(repo: Repo) -> list[str]:
    """No CI job downloads the cases but through the committed steps, and every checkout is bare.

    Every `actions/checkout` declares `lfs: false`, so no checkout downloads an
    LFS object — the action's default is the same today, and declaring it is
    what keeps a later default or a copied step from spending the account's LFS
    bandwidth on every job. A run line reaches the cases when it runs git-lfs,
    or calls a recipe that does, however many recipes down: which recipes do is
    read off the justfile, so `just skilltest`, which fetches before replaying,
    counts as surely as `just real-prints-fetch`. A job with such a line must
    carry `ci-steps.yml` verbatim, which restores the store from the Actions
    cache and downloads only on a miss, and may have none before those steps;
    after them the store is whole, and a fetch there downloads nothing. Those
    steps run only where the job's own `REAL_PRINTS_STORE` is `true`, so the
    job must set it: a job leaving it out would skip all of them.
    """
    canonical = _ci_steps(repo)
    if isinstance(canonical, str):
        return [canonical]
    justfile = repo.root / "justfile"
    reaching = (
        _reaching(recipes(justfile.read_text(encoding="utf-8")))
        if justfile.is_file()
        else frozenset()
    )
    findings: list[str] = []
    for path in repo.workflow_paths:
        for job_name, job in jobs_of(load_workflow(path)).items():
            where = f"{path.name}: job `{job_name}`"
            steps = steps_of(job)
            for step in steps:
                uses = step.get("uses")
                if not isinstance(uses, str) or uses.split("@", 1)[0] != "actions/checkout":
                    continue
                options = step.get("with")
                if not isinstance(options, dict) or options.get("lfs") is not False:
                    findings.append(
                        f"{where} checks out with `{uses}` and no `lfs: false`, so the checkout "
                        f"may download every LFS object: declare `lfs: false`"
                    )
            if not any(_reaches(command, reaching) for command in run_commands(job)):
                continue
            split = _split(steps, canonical)
            if split is None:
                findings.append(
                    f"{where} reaches the real-print cases' LFS objects without carrying "
                    f"{CI_STEPS} verbatim: fetch them through those steps"
                )
                continue
            switch = job.get("env")
            if not isinstance(switch, dict) or CI_STEPS_SWITCH not in switch:
                findings.append(
                    f"{where} carries {CI_STEPS} without setting `{CI_STEPS_SWITCH}` in its "
                    f'`env`, so every one of those steps is skipped: set it to `"true"`, or '
                    f"to the expression naming the runs that need the store"
                )
            findings.extend(
                f"{where} runs `{command}`, which reaches the cases' LFS objects, before "
                f"{CI_STEPS}: run it after those steps, once the store is whole"
                for command in run_commands({"steps": split[0]})
                if _reaches(command, reaching)
            )
    return findings
