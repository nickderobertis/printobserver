"""What each client's generated walk drives, worked out once for all three.

The walk is generated rather than written because of what it is for: a client
that gained a method the walk did not drive would be a method nothing proved
anything about, and a walk written by hand is exactly where that happens. Here
the plan comes from the same operation list the methods do, so the two cannot
come apart — and the drift gate refuses a tree in which a committed walk is not
what this writes.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from typing import NamedTuple
from urllib.parse import quote

from contract_codegen.examples import (
    TEXT,
    answer_of,
    argument_of,
    known_event,
    rejection_of,
    unknown_event,
)
from contract_codegen.model import (
    ACTOR_PARAMETER,
    ENVELOPE,
    REASON_PARAMETER,
    Contract,
    ListOf,
    Operation,
    Parameter,
    Ref,
    Struct,
)

#: The reason every mutating call of the walk carries.
REASON = "a generated walk is asking"


@dataclass(frozen=True, slots=True)
class Step:
    """One operation, as the walk drives it."""

    operation: Operation
    #: Every value the method is called with, in method order.
    arguments: tuple[tuple[Parameter, object], ...]
    #: The request target the call must reach.
    target: str
    #: The body the server must receive, or `None` where the call sends none.
    body: dict[str, object] | None
    #: The document the host answers, and what the method must answer back.
    answer: object
    #: The document the host refuses a mutating call with, or `None`.
    rejection: object | None

    @property
    def name(self) -> str:
        """The operation's own name."""
        return self.operation.name

    @property
    def method(self) -> str:
        """The method the call is made by."""
        return self.operation.method


def _value(parameter: Parameter, contract: Contract) -> object:
    """The value the walk calls one method with for one of its parameters."""
    if parameter.name == REASON_PARAMETER:
        return REASON
    return argument_of(parameter.carried, contract)


def _query_text(value: object) -> str:
    """One query value as a target carries it: a flag as `true` or `false`."""
    if isinstance(value, bool):
        return "true" if value else "false"
    return str(value)


def plan(contract: Contract) -> tuple[Step, ...]:
    """Every step of the walk, one per operation the server declares."""
    steps: list[Step] = []
    for operation in contract.operations:
        arguments = tuple(
            (parameter, _value(parameter, contract)) for parameter in operation.supplied()
        )
        given = dict(
            (parameter.name, value) for parameter, value in arguments if parameter.located != "path"
        )
        target = operation.path
        for parameter in operation.parameters:
            if parameter.located == "path":
                target = target.replace(f"{{{parameter.name}}}", TEXT)
        asked = "&".join(
            f"{parameter.name}={_query_text(item)}"
            for parameter, value in arguments
            if parameter.located == "query"
            for item in (value if isinstance(value, list) else [value])
        )
        body: dict[str, object] | None = None
        if any(parameter.located == "body" for parameter in operation.parameters):
            body = {
                name: value for name, value in given.items() if _located(operation, name) == "body"
            }
            if _located(operation, ACTOR_PARAMETER) == "body":
                # Who a client acts as is what it was made with rather than
                # what a call says, so a body carries it although no method
                # takes it. An operation that declares none — replacing a
                # manifest asks nothing of the machine — sends none.
                body[ACTOR_PARAMETER] = argument_of(Ref("Actor"), contract)
        steps.append(
            Step(
                operation=operation,
                arguments=arguments,
                target=f"{target}?{asked}" if asked else target,
                body=body,
                answer=answer_of(operation, contract),
                rejection=rejection_of(operation, contract) if operation.rejectable else None,
            )
        )
    return tuple(steps)


@dataclass(frozen=True, slots=True)
class EventStep:
    """The one step that drives the kind table: a history read over two events.

    The answer carries one event under a kind the client knows, with that
    payload type's own example value, and one under a kind no client knows.
    What the walk asserts is that both come back with their kind and payload
    preserved, that the known one's payload reads as its type through the
    table, and that the unknown one's accessor answers nothing while the
    opaque payload is still there.
    """

    #: The read step the events are served through.
    step: Step
    #: The field of the answer that lists the events.
    field: str
    #: The kind the known event is under, and its payload type's name.
    known_kind: str
    known_type: str
    #: The known event, and the unknown one.
    known: dict[str, object]
    unknown: dict[str, object]

    @property
    def answer(self) -> dict[str, object]:
        """The document the host answers, carrying both events."""
        answered = self.step.answer
        if not isinstance(answered, dict):  # pragma: no cover - guarded by event_step
            msg = f"`{self.step.name}` answers something events cannot be carried in"
            raise ValueError(msg)
        return {**answered, self.field: [self.known, self.unknown]}


def event_step(contract: Contract) -> EventStep | None:
    """The step that lists events, when the contract declares any kind at all.

    Raises:
        ValueError: If the contract declares event kinds and no operation
            answers a list of the envelope — a kind table nothing could be
            driven against.
    """
    if not contract.event_kinds:
        return None
    for step in plan(contract):
        answered = contract.by_name.get(step.operation.answer)
        if not isinstance(answered, Struct):
            continue
        for entry in answered.fields:
            if entry.type == ListOf(Ref(ENVELOPE)):
                known = known_event(contract)
                return EventStep(
                    step=step,
                    field=entry.name,
                    known_kind=known.kind,
                    known_type=known.payload_type,
                    known=known.event,
                    unknown=unknown_event(contract),
                )
    msg = (
        f"the contract declares event kinds and no operation answers a list of "
        f"`{ENVELOPE}` for the kind table to be driven against"
    )
    raise ValueError(msg)


def _located(operation: Operation, name: str) -> str:
    """Where one value of a request travels."""
    for parameter in operation.parameters:
        if parameter.name == name:
            return parameter.located
    return ""


def document(value: object) -> str:
    """One example document, as the text a generated walk carries it as."""
    return json.dumps(value, sort_keys=True)


def actor(contract: Contract) -> str:
    """The actor every client of the walk is made with, as a document."""
    return document(argument_of(Ref("Actor"), contract))


class Ordered(NamedTuple):
    """One operation's place in the walk against a real supervisor."""

    #: The operation's own name.
    name: str
    #: The state the machine has to be in for it to be answered; empty is any.
    state: str
    #: The rejection the policy answers it with from that state, or empty for
    #: an operation that is carried out there.
    refused: str = ""
    #: The words the server itself declines it with, in its own error shape
    #: under `DECLINED_STATUS`, or empty for an operation it carries out. This
    #: is what the walk's world answers rather than what any world would: it
    #: is used only where that world lacks what the operation needs.
    declined: str = ""
    #: Whether the walk first waits for tool 0 to read within 5 C of its
    #: target, as a person warms a nozzle before asking for a resume.
    warmed: bool = False


#: The status a server declines an operation under when what the operation
#: needs is not there to use: answered in the server's own error shape, with
#: no record, because nothing was decided.
DECLINED_STATUS = 503

#: What the walk's world declines a recheck of the camera with: it configures
#: no camera, so there is no frame to judge. The fetched-frame path is proven
#: against a scripted camera by the command's own journeys.
NO_CAMERA = "no camera is configured to judge: set the server's `[camera] snapshot_url`"

#: What the walk's world declines a check of the camera on the empty sheet
#: with, for the same want. Every verdict of a check with a camera is proven
#: against a scripted camera by the command's own journeys.
NO_CAMERA_TO_CHECK = "no camera is configured to check: set the server's `[camera] snapshot_url`"


#: The order the walk against a **real** supervisor drives the operations in,
#: and the state the machine has to be in for each to be answered rather than
#: refused for want of one. `""` is any state.
#:
#: A real printer is a state machine, and the policy refuses an action that is
#: not valid from where the machine is — so an all-operation walk against one
#: has an order, and this is it. The set below is held to the server's own
#: operation list by `plan_live`: an operation with no place here stops the
#: generator, which is what keeps a new operation from arriving with nothing
#: driving it.
LIVE_ORDER: tuple[Ordered, ...] = (
    # First, while the instant the world came up at is still a fresh reading's.
    Ordered("report_fans", ""),
    Ordered("status", ""),
    Ordered("context", ""),
    Ordered("image", ""),
    Ordered("manifest_set", ""),
    Ordered("manifest_get", ""),
    Ordered("history", ""),
    # The print's events replayed from its first, at once: a wait here would
    # only be the walk's own time spent.
    Ordered("events", ""),
    # A look at once rather than a wait: nothing arrives for a print no turn is
    # running for, so a wait here would only be the walk's own time spent.
    Ordered("look", ""),
    # A look at the printer with no print named, at once for the same reason:
    # the frame is the printer's, taken whatever the machine is doing.
    Ordered("printer_look", ""),
    # The print's camera judged again on a fresh frame, at once: it asks nothing
    # of the machine, so it is answered from wherever the machine is. The world
    # configures no camera, so the server declines it for want of one.
    Ordered("recheck_camera", "", declined=NO_CAMERA),
    # The camera checked on the empty sheet, at once and from wherever the
    # machine is, for it asks nothing of it; declined for want of a camera.
    Ordered("check_camera", "", declined=NO_CAMERA_TO_CHECK),
    # Whether the supervising agent's harness can run a turn, answered from
    # wherever the machine is: it asks nothing of the machine. The world runs
    # its supervisor with no harness on its path, so the answer is that it
    # cannot — an answer rather than a refusal, which is what a check is.
    Ordered("check_harness", ""),
    # Whether the failure detector's record is read, answered from wherever the
    # machine is: it asks nothing of the machine. The world configures no
    # Obico API, so the answer is that it is not — an answer, as a check's is.
    Ordered("check_detector", ""),
    # Whether the print is ready to resume, answered from wherever the machine
    # is: it asks nothing of the machine. The print is printing here, so the
    # answer is that there is nothing to resume — an answer, as a check's is.
    Ordered("check_resume", ""),
    # A setting the operator keeps for the print the bring-up left, answered
    # from wherever the machine is: it asks nothing of the machine and binds the
    # agent alone, so it holds back nothing the walk asks for.
    Ordered("hold_setting", ""),
    # The bring-up left a print running, so the walk sets it down and starts
    # one — which is also the only order in which both are answered.
    Ordered("cancel", "printing"),
    # With the print set down and before the next starts, the printer is
    # idle: where a recovery is asked for. Z is not trusted — the bring-up
    # print was not started by this supervisor — so the walk lifts, sets the
    # fan and homes Z with the bed asserted clear, and only then makes the
    # moves that need Z, each with the operator's word that the nozzle is clear.
    # It cools last, so nothing is left heating. The operator's word that the
    # bed is clear is recorded first, which the start below ends.
    Ordered("recover_status", "operational"),
    Ordered("bed_clear", "operational"),
    Ordered("recover_lift", "operational"),
    Ordered("recover_fan", "operational"),
    Ordered("recover_home_z", "operational"),
    Ordered("recover_heat", "operational"),
    Ordered("recover_park", "operational"),
    Ordered("recover_home_xy", "operational"),
    Ordered("recover_cool", "operational"),
    Ordered("start_print", "operational"),
    Ordered("set_feedrate_factor", "printing"),
    Ordered("set_flowrate_factor", "printing"),
    Ordered("set_fan_percent", "printing"),
    Ordered("set_tool_target_c", "printing"),
    Ordered("set_bed_target_c", "printing"),
    # The chamber's two actions while printing: with no chamber command read
    # for the print, restoring hands the fans back to the firmware.
    Ordered("set_chamber_fan", "printing"),
    Ordered("restore_chamber", "printing"),
    Ordered("acknowledge_failure", ""),
    Ordered("pause", "printing"),
    # Last of the actions that move the machine, so the walk leaves it
    # printing — where the bring-up left it, and where the scripted
    # environment's own suite expects it. The virtual printer holds no pause of
    # its own, so it does not warm its nozzle on resume, and a resume asked of
    # one colder than 5 C below its target is refused as `nozzle_not_ready`:
    # the walk waits for it to warm first, as the refusal tells a person to.
    Ordered("resume", "paused", warmed=True),
    # A close of the print the machine is running is refused, naming the state
    # it is in: the print is not over. Closing one the machine has finished is
    # proven against a stood-in machine, which can be left idle with a record
    # still open; a real one is read, and the read closes it first.
    Ordered("close_print", "printing", "print_still_active"),
    # The spool ledger is the printer's rather than a print's, so it is
    # answered from wherever the machine is. The world registered a spool for
    # the walk as it came up; the walk loads, unloads, corrects and finally
    # retires that one, so nothing it does is left on a tool.
    Ordered("spools", ""),
    Ordered("spool", ""),
    Ordered("printer_history", ""),
    Ordered("preflight", ""),
    Ordered("register_spool", ""),
    Ordered("load_spool", ""),
    Ordered("unload_spool", ""),
    Ordered("adjust_spool", ""),
    Ordered("retire_spool", ""),
    # After every action rather than before: a listing may open a print for the
    # running job, and an action is recorded against the most recently opened
    # open print, so a listing earlier would move the walk's own actions onto
    # a print the walk is not reading.
    Ordered("prints", ""),
)

#: The one operation whose answer names the print every step after it is about.
#:
#: A start opens a print of its own when none is open — and the walk has just
#: cancelled the one the bring-up left, which the next read finds over and ends —
#: so the walk follows the print the start's `record.print_id` names rather than
#: acting on the one the cancel ended.
FOLLOWED = "start_print"

#: The token of a value the real walk leaves out: an optional one, given no
#: value, which neither the target nor the body carries.
ABSENT = "absent"

#: What the real walk supplies for one value, by the operation and the value it
#: is for, and by the value alone where every operation supplies the same. The
#: names beginning `world.` are read off the supervisor the walk brought up;
#: everything else is written out.
LIVE_VALUES: dict[tuple[str, str], str] = {
    ("*", "print_id"): "world.print_id",
    ("*", "image_id"): "world.image_id",
    ("*", "event_id"): "world.event_id",
    ("*", "file_name"): "world.file_name",
    ("*", "manifest"): "manifest",
    ("*", "reason"): "reason",
    ("*", "duration_s"): "60",
    ("*", "limit"): "20",
    ("look", "wait_s"): "0",
    ("printer_look", "wait_s"): "0",
    ("events", "wait_s"): "0",
    ("context", "since"): "world.event_id",
    ("events", "after"): ABSENT,
    ("events", "kinds"): ABSENT,
    ("events", "exclude_kinds"): ABSENT,
    ("*", "disposition"): "disposition:continue",
    ("close_print", "outcome"): "outcome:interrupted",
    ("set_feedrate_factor", "factor"): "1.1",
    ("set_flowrate_factor", "factor"): "1.0",
    ("set_fan_percent", "percent"): "50.0",
    ("set_chamber_fan", "percent"): "40.0",
    ("set_tool_target_c", "tool"): "0",
    ("set_tool_target_c", "target_c"): "210.0",
    ("set_bed_target_c", "target_c"): "60.0",
    # The walk starts its print the ordinary way, with every check standing:
    # an override is a decision for whoever is at the machine.
    ("start_print", "override_filament_check"): "bool:false",
    ("start_print", "override_material_check"): "bool:false",
    ("start_print", "override_sheet_check"): "bool:false",
    ("resume", "user_approved"): "bool:false",
    ("preflight", "sheet"): "text:sheet",
    ("check_camera", "sheet"): "text:sheet",
    # Not a whole number: Rust and JavaScript render a whole float without its
    # `.0` and Python with it, so only a fractional height puts one target on
    # the wire from all three clients.
    ("check_camera", "bed_z_mm"): "30.5",
    ("*", "spool_id"): "world.spool_id",
    ("hold_setting", "setting"): "text:setting",
    ("hold_setting", "held"): "bool:true",
    ("report_fans", "read_at"): "world.read_at",
    ("report_fans", "chamber_1_percent"): ABSENT,
    ("report_fans", "chamber_1_rpm"): ABSENT,
    ("report_fans", "chamber_2_percent"): ABSENT,
    ("report_fans", "chamber_2_rpm"): ABSENT,
    ("report_fans", "filtration_percent"): "55.0",
    ("report_fans", "filtration_rpm"): "1800.0",
    ("spools", "include_retired"): "bool:true",
    ("printer_history", "kinds"): "kinds:spool_registered",
    ("printer_history", "since"): "text:since",
    ("printer_history", "until"): "text:until",
    ("printer_history", "before"): ABSENT,
    ("register_spool", "name"): "text:name",
    ("register_spool", "material"): "text:material",
    ("register_spool", "color"): "text:color",
    ("register_spool", "initial_g"): "1000.0",
    ("register_spool", "remaining_g"): "900.0",
    ("register_spool", "diameter_mm"): "1.75",
    ("register_spool", "density_g_cm3"): "1.24",
    ("register_spool", "tare_g"): "200.0",
    ("load_spool", "tool"): "0",
    ("recover_lift", "mm"): "5.0",
    ("recover_fan", "percent"): "50.0",
    ("recover_heat", "tool"): "0",
    ("recover_heat", "target_c"): "150.0",
    ("recover_heat", "clearance_asserted"): "bool:true",
    ("recover_park", "clearance_asserted"): "bool:true",
    ("recover_home_xy", "clearance_asserted"): "bool:true",
    ("recover_home_z", "bed_clear_asserted"): "bool:true",
    # A correction is from exactly one figure: the remaining one, and no
    # scale reading beside it.
    ("adjust_spool", "remaining_g"): "800.0",
    ("adjust_spool", "gross_g"): ABSENT,
}

#: The text each `text:` token of the real walk stands for, which every
#: emitter writes as a string of its own language.
LIVE_TEXT: dict[str, str] = {
    "since": "2020-01-01T00:00:00Z",
    "until": "2999-12-31T23:59:59Z",
    "name": "a spool the generated walk registers",
    "material": "PLA",
    "color": "black",
    "sheet": "smooth-pei",
    "setting": "fan",
}


@dataclass(frozen=True, slots=True)
class LiveStep:
    """One operation, as the walk against a real supervisor drives it."""

    operation: Operation
    #: The state the machine has to be in first, or empty for any.
    state: str
    #: Every value the method is called with, in method order, as the token the
    #: emitters render into their own language.
    arguments: tuple[tuple[Parameter, str], ...]
    #: The rejection the policy answers it with, or empty when it is carried
    #: out.
    refused: str = ""
    #: The words the server declines it with under `DECLINED_STATUS`, or empty
    #: when it is carried out.
    declined: str = ""
    #: Whether it first waits for tool 0 to read within 5 C of its target.
    warmed: bool = False

    @property
    def name(self) -> str:
        """The operation's own name."""
        return self.operation.name

    @property
    def method(self) -> str:
        """The method the call is made by."""
        return self.operation.method

    @property
    def follows(self) -> bool:
        """Whether every step after this one is about the print its answer names."""
        return self.name == FOLLOWED


def plan_live(contract: Contract) -> tuple[LiveStep, ...]:
    """Every step of the real-supervisor walk, one per operation.

    Raises:
        ValueError: If the declared order names an operation the server does
            not serve, omits one it does, or leaves a value of one with nothing
            to supply it. Each of those is an operation, or a value of one,
            that would otherwise arrive with nothing driving it.
    """
    served = {operation.name: operation for operation in contract.operations}
    ordered = [entry.name for entry in LIVE_ORDER]
    missing = sorted(set(served) - set(ordered))
    invented = sorted(set(ordered) - set(served))
    if missing or invented:
        msg = (
            f"the real-supervisor walk's declared order omits {missing} and names "
            f"{invented}, which the server does not serve. Every operation it serves "
            f"has a place in that order, and nothing else does."
        )
        raise ValueError(msg)

    steps: list[LiveStep] = []
    for ordered in LIVE_ORDER:
        name = ordered.name
        operation = served[name]
        supplied: list[tuple[Parameter, str]] = []
        for parameter in operation.supplied():
            given = LIVE_VALUES.get((name, parameter.name)) or LIVE_VALUES.get(
                ("*", parameter.name)
            )
            if given is None:
                msg = (
                    f"`{name}` takes `{parameter.name}`, and the real-supervisor walk "
                    f"has nothing to supply it with. A value a real machine has to be "
                    f"given cannot be guessed at."
                )
                raise ValueError(msg)
            supplied.append((parameter, given))
        steps.append(
            LiveStep(
                operation=operation,
                state=ordered.state,
                arguments=tuple(supplied),
                refused=ordered.refused,
                declined=ordered.declined,
                warmed=ordered.warmed,
            )
        )
    return tuple(steps)


def rejected_live(contract: Contract) -> tuple[LiveStep, ...]:
    """Every step the real-supervisor walk drives as a refused action.

    One per method carrying an action of the vocabulary. What refuses them is
    the grant: the policy takes that decision before it looks at the state, the
    interval or the bounds, so one client acting as an actor class granted
    nothing is refused every action from wherever the machine happens to be.
    Keeping a setting is not among them: it is the operator's whatever they are
    granted, and refused to the agent alone, whom no credential of this walk is.
    """
    return tuple(
        step
        for step in plan_live(contract)
        if step.operation.rejectable and step.operation.effect != "hold"
    )


#: The prefix of a token naming a value the world the walk runs in carries.
WORLD_PREFIX = "world."


@dataclass(frozen=True, slots=True)
class FromWorld:
    """A value the world the walk runs in carries, by its attribute's name."""

    attribute: str


@dataclass(frozen=True, slots=True)
class Text:
    """A string, which every emitter writes in its own language."""

    text: str


@dataclass(frozen=True, slots=True)
class Kinds:
    """A list of timeline kinds, sent once per kind."""

    kinds: tuple[str, ...]


@dataclass(frozen=True, slots=True)
class Flag:
    """True or false."""

    value: bool


@dataclass(frozen=True, slots=True)
class Absent:
    """A value left out: neither the target nor the body carries it."""


@dataclass(frozen=True, slots=True)
class Written:
    """Anything else, which an emitter writes out through its own table."""

    token: str


#: What one token of the real walk is, once it is read.
Token = FromWorld | Text | Kinds | Flag | Absent | Written


def parsed(token: str) -> Token:
    """What one token of `LIVE_VALUES` stands for, read once.

    The table spells its values as text so that every emitter can key its own
    rendering on one string; this is the one place that text is read for what
    it is.
    """
    if token == ABSENT:
        return Absent()
    if token.startswith(WORLD_PREFIX):
        return FromWorld(token.removeprefix(WORLD_PREFIX))
    match token.split(":", 1):
        case ["text", named]:
            return Text(LIVE_TEXT[named])
        case ["kinds", listed]:
            return Kinds(tuple(listed.split(",")))
        case ["bool", "true" | "false" as said]:
            return Flag(said == "true")
        case _:
            return Written(token)


class Asked(NamedTuple):
    """One value a real call carries after the question mark, as its target says."""

    #: The value's own name.
    name: str
    #: The world's value it is, when it is one; empty when `text` is the value.
    world: str
    #: The value as the target carries it, escaped, when it is not the world's.
    text: str


def live_query(step: LiveStep) -> tuple[Asked, ...]:
    """Every value one real call carries after the question mark, in order.

    A value left out is not there; a list is there once per item; text is
    escaped exactly as every client escapes a query value — everything but the
    unreserved characters — so the target a step asserts is the one the call
    reaches.
    """
    found: list[Asked] = []
    for parameter, token in step.arguments:
        if parameter.located != "query":
            continue
        match parsed(token):
            case Absent():
                continue
            case FromWorld(attribute):
                found.append(Asked(parameter.name, attribute, ""))
            case Kinds(kinds):
                found.extend(Asked(parameter.name, "", quote(kind, safe="")) for kind in kinds)
            case Text(text):
                found.append(Asked(parameter.name, "", quote(text, safe="")))
            case Flag(value):
                found.append(Asked(parameter.name, "", "true" if value else "false"))
            case Written(written):
                found.append(Asked(parameter.name, "", written))
    return tuple(found)


def live_text(token: str) -> str | None:
    """The text a `text:` token stands for, or `None` for any other token."""
    match parsed(token):
        case Text(text):
            return text
        case _:
            return None


def live_kinds(token: str) -> list[str] | None:
    """The kinds a `kinds:` token stands for, or `None` for any other token."""
    match parsed(token):
        case Kinds(kinds):
            return list(kinds)
        case _:
            return None
