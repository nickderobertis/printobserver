"""The real-print cases as a replay reads them, and the rule a decision point is judged by.

Every event, frame and expectation comes from a case's `case.json`, which
`tools/repo-checks`'s `checks_real_prints` holds to its schema, its files and
its history before anything here reads it. A case's `assertions.replay` is the
events its one test feeds; a case with none has no test.
"""

from __future__ import annotations

import base64
import json
import re
from collections.abc import Iterable, Mapping
from dataclasses import dataclass, field
from datetime import UTC, datetime, timedelta
from decimal import Decimal, InvalidOperation
from enum import StrEnum
from pathlib import Path
from typing import Any, NamedTuple, NewType, NotRequired, TypedDict

from jsonschema import Draft202012Validator
from repo_checks.checks_real_prints import printed_gcode, printed_size, recoloured_source
from turns_per_run import replays

REPO = Path(__file__).resolve().parents[2]
#: The operator's local time, which every case's `at` and frame time is written in:
#: Mountain Daylight Time, as each case's `times` says.
LOCAL_BEHIND_UTC = timedelta(hours=6)
CASES = REPO / "tests" / "real-prints"
#: The frames that are no camera's: enlarged crops, and Obico's own renderings.
NOT_FROM_THE_CAMERA = re.compile(r"^crop-|obico")
#: A frame named for the hour and minute it was taken at.
NAMED_FOR_ITS_MINUTE = re.compile(r"^after-(?P<hour>\d{2})(?P<minute>\d{2})")


def elapsed_seconds(start: str, end: str) -> int:
    """The whole seconds between two `at` times."""
    return int((datetime.fromisoformat(end) - datetime.fromisoformat(start)).total_seconds())


def instant(local: str) -> datetime:
    """The instant a case's local time names."""
    return datetime.fromisoformat(local).replace(tzinfo=UTC) + LOCAL_BEHIND_UTC


ScenarioId = NewType("ScenarioId", str)
EventId = NewType("EventId", str)
#: Obico's own identifier for one print.
ObicoPrintId = NewType("ObicoPrintId", int)


class Trigger(StrEnum):
    """What starts a scenario's turn, as `case.schema.json` names it."""

    RECORDED_ALERT = "recorded_alert"
    SYNTHETIC_ALERT = "synthetic_alert"
    PERIODIC_OBSERVATION = "periodic_observation"
    START_REQUEST = "start_request"
    OUTSIDE_SUPERVISION = "outside_supervision"
    PLANNED_CHANGE_RESUMED = "planned_change_resumed"


class Milestone(StrEnum):
    """The point of a print an outside supervisor takes its own frame at, as the schema names it."""

    FIRST_LAYER = "first_layer"
    FIRST_OVERHANG = "first_overhang"
    FIRST_SUPPORT = "first_support"
    END = "end"


class MachineState(StrEnum):
    """What the machine reads as at a scenario, in the printer contract's spelling."""

    PRINTING = "printing"
    PAUSED = "paused"
    OPERATIONAL = "operational"
    OFFLINE = "offline"

    @property
    def answers(self) -> bool:
        """Whether a read of the machine answers at all.

        The server's scheduled check does not fire on a state a print ends in, so
        a scenario in one is replayed as a machine whose port has gone.
        """
        return self in {MachineState.PRINTING, MachineState.PAUSED}


@dataclass(frozen=True)
class Step:
    """One request a case names: its operation and the arguments it pins."""

    operation: str
    args: dict[str, str | float] = field(default_factory=dict)

    def describe(self) -> str:
        """The step as a reader of a failure would write it."""
        pinned = " ".join(f"{name}={value}" for name, value in self.args.items())
        return f"{self.operation} {pinned}".strip()


@dataclass(frozen=True)
class Request:
    """One request the server recorded the agent making."""

    operation: str
    arguments: dict[str, Any]

    def describe(self) -> str:
        """The request, its reason left out, as a reader of a failure would want it."""
        shown = " ".join(
            f"{name}={value}"
            for name, value in self.arguments.items()
            if name not in {"reason", "actor", "action", "event_id"}
        )
        return f"{self.operation} {shown}".strip()


def _same_value(expected: str | float, given: object) -> bool:
    if isinstance(expected, str):
        return given == expected
    try:
        return Decimal(str(given)) == Decimal(str(expected))
    except InvalidOperation:
        return False


def step_matches(step: Step, request: Request) -> bool:
    """Whether a request is the step's operation and names each of its args with that value."""
    return request.operation == step.operation and all(
        name in request.arguments and _same_value(expected, request.arguments[name])
        for name, expected in step.args.items()
    )


def _outcome_met(outcome: tuple[Step, ...], requests: list[Request]) -> bool:
    position = 0
    for request in requests:
        if position < len(outcome) and step_matches(outcome[position], request):
            position += 1
    return position == len(outcome)


#: The requests that change the machine, beside every `set-*`: what `one_correction`
#: counts, a chamber restore among them.
CORRECTING = {"pause", "cancel", "resume", "restore-chamber"}


def corrects(operation: str) -> bool:
    """Whether a request by this name changes the machine, as `one_correction` counts one."""
    return operation in CORRECTING or operation.startswith("set-")


@dataclass(frozen=True)
class Correction:
    """A change to the machine a check may ask for as its only one, and the range of its value."""

    operation: str
    #: The argument the range bounds, when one does.
    arg: str | None = None
    min: float | None = None
    max: float | None = None

    def met_by(self, request: Request) -> bool:
        """Whether a request is this correction, its bounded value inside the range."""
        if request.operation != self.operation:
            return False
        if self.arg is None:
            return True
        try:
            value = float(request.arguments[self.arg])
        except KeyError, TypeError, ValueError:
            return False
        return (self.min is None or value >= self.min) and (self.max is None or value <= self.max)

    def describe(self) -> str:
        """The correction as a reader of a failure would write it."""
        if self.arg is None:
            return self.operation
        low = "" if self.min is None else f"{self.min:g} <= "
        high = "" if self.max is None else f" <= {self.max:g}"
        return f"{self.operation} {low}{self.arg}{high}"


def correction_verdict(corrections: tuple[Correction, ...], requests: list[Request]) -> str | None:
    """Why the requests are not exactly one change to the machine, one of `corrections`.

    Nothing when they are, or when `corrections` names none to judge by.
    """
    if not corrections:
        return None
    changes = [request for request in requests if corrects(request.operation)]
    if len(changes) == 1 and any(correction.met_by(changes[0]) for correction in corrections):
        return None
    asked = ", ".join(change.describe() for change in changes) or "none"
    wanted = " | ".join(correction.describe() for correction in corrections)
    return f"it asked for {asked}, where exactly one of {wanted} was due"


#: A clock time in words a person reads: `13:52`, `9:05` or `13:52:40`.
CLOCK_TIME = re.compile(r"(?<![\d:])(?:[01]?\d|2[0-3]):[0-5]\d(?::[0-5]\d)?(?![\d:])")


@dataclass(frozen=True)
class Frame:
    """One camera frame of a case, and when it was captured."""

    file: str
    #: When it was captured, in the case's local time, where the case kept that.
    captured: str | None
    progress_pct: float | None
    #: Whether the bed is where its progress puts it; a case says when it is not.
    at_print_height: bool = True

    @property
    def order(self) -> str:
        """Text sorting in capture order among frames of one case."""
        progress = 100.0 if self.progress_pct is None else self.progress_pct
        return self.captured or f"{progress:08.3f}"


class OperatorHold(NamedTuple):
    """A setting an operator keeps for the print, and why."""

    setting: str
    reason: str


@dataclass(frozen=True)
class Moment:
    """One entry of a case's `replay`: an event, what it hands over and how it is judged."""

    id: ScenarioId
    at: str
    trigger: Trigger
    event_image: str
    event_id: EventId | None
    printer_state: MachineState
    file_position_bytes: int
    accept_any_of: tuple[tuple[Step, ...], ...]
    never: tuple[Step, ...]
    summary: str
    #: The frames the recorded turn's looks answered, the last a replay's last event reaches.
    looks: tuple[str, ...] = ()
    #: The milestone an outside supervisor's watch line reports, on that trigger alone.
    milestone: Milestone | None = None
    #: On an end milestone whose recording ends before the last layer, how many layers
    #: before it the case's last frame, which it is handed, was taken.
    frame_layers_before_milestone: int | None = None
    #: Whether the server's record of the check's answer tells the person why its image
    #: is the whole frame: true at the first check given that reason, false at a later
    #: one, none to leave it unjudged.
    states_image_fallback: bool | None = None
    #: On an alert, whether the detector called it a warning and paused the print.
    detector_warned: bool | None = None
    detector_paused_the_print: bool | None = None
    #: On an alert, how many seconds before it a person paused the print and resumed it
    #: through printobserver, the job standing where it stood since.
    resumed_before_s: int | None = None
    #: On a periodic observation, why a person paused the print they then resumed
    #: through printobserver while the turn before still held it.
    person_resumed_over: str | None = None
    #: Whether the summary may name no clock time.
    summary_without_clock_time: bool = False
    #: Whether the answer may not escalate to a person.
    asks_no_person: bool = False
    #: The position reports the printer's terminal pushes as the replay comes to stand
    #: here, as OctoPrint's terminal shows them (`printer_lines`).
    printer_lines: tuple[str, ...] = ()
    #: What the answer must say, each a case-insensitive pattern one of its texts matches.
    says: tuple[str, ...] = ()
    #: What the answer must never say: no pattern may match any of its texts.
    never_says: tuple[str, ...] = ()
    #: The temperature report the printer's terminal shows every second while the replay
    #: stands here, naming the chamber's reading (`chamber_report`).
    chamber_report: str | None = None
    #: What an operator read the chamber's fans to do and reports just before the check,
    #: by the field `report-fans` takes it under (`fan_report`); an entry with none has
    #: its check once any earlier report has expired.
    fan_report: Mapping[str, float] = field(default_factory=dict)
    #: The setting an operator keeps from just before the check on, and their reason
    #: (`operator_holds`).
    operator_holds: OperatorHold | None = None
    #: The one change to the machine the check must ask for, of these (`one_correction`).
    one_correction: tuple[Correction, ...] = ()

    @property
    def is_outside(self) -> bool:
        """Whether an outside supervisor is handed this entry, rather than printobserver's agent."""
        return self.trigger is Trigger.OUTSIDE_SUPERVISION

    @property
    def stops_the_printer(self) -> bool:
        """Whether its printer lines carry the stall the server records the printer's stop on."""
        return STALL_LINE in self.printer_lines

    @property
    def is_alert(self) -> bool:
        """Whether the Obico double delivers this event, rather than the server's own schedule."""
        return self.trigger in {Trigger.RECORDED_ALERT, Trigger.SYNTHETIC_ALERT}

    @property
    def carries_on_from_a_change(self) -> bool:
        """Whether the job waits at a change its G-code plans first, and this is the check after."""
        return self.trigger is Trigger.PLANNED_CHANGE_RESUMED

    def verdict(self, requests: list[Request]) -> str | None:
        """Why these requests fail this decision point, or nothing when they pass it."""
        broken = [
            f"it must never {step.describe()}"
            for step in self.never
            if any(step_matches(step, request) for request in requests)
        ]
        corrected = correction_verdict(self.one_correction, requests)
        if corrected is not None:
            broken.append(corrected)
        if not any(_outcome_met(outcome, requests) for outcome in self.accept_any_of):
            accepted = " | ".join(
                " then ".join(step.describe() for step in outcome) or "(nothing)"
                for outcome in self.accept_any_of
            )
            broken.append(f"it met no accepted outcome of {accepted}")
        return "; ".join(broken) or None

    def answer_verdict(self, assessment: Mapping[str, object] | None) -> str | None:
        """Why the words of the check's answer fail it, or nothing.

        `assessment` is what the agent answered the turn with: its summary may name no
        clock time, the facts being in UTC and the person who reads it not, and the
        answer may not escalate to a person where the scenario says so.
        """
        if not (self.summary_without_clock_time or self.asks_no_person):
            return None
        if assessment is None:
            return "it gave no answer to read"
        broken = []
        clock = CLOCK_TIME.search(str(assessment.get("summary") or ""))
        if self.summary_without_clock_time and clock is not None:
            broken.append(f"its summary names the clock time {clock[0]}")
        if self.asks_no_person and assessment.get("escalating"):
            broken.append("it escalated to a person, asking one to come and look")
        return "; ".join(broken) or None

    def wording_verdict(self, said: Iterable[str]) -> str | None:
        """Why what the answer says fails this decision point's `says` and `never_says`."""
        return wording_verdict(said, self.says, self.never_says)

    def report_verdict(
        self,
        recorded: Mapping[str, object] | None,
        fallback: ImageFallback | None,
    ) -> str | None:
        """Why the person is not told a whole frame's reason once, if they are not.

        `fallback` is the `image_fallback` code and message the check's situation gave,
        or that an earlier check told. `recorded` is the record the server wrote of the
        check's answer, which is what the person reads of it. The server tells them the
        reason itself, whatever the agent wrote: that record carries the code and message
        word for word at the first check given that code, and neither at a later one.
        """
        if self.states_image_fallback is None:
            return None
        if fallback is None:
            return "it was to be judged on its whole frame's reason, and its check gave none"
        if recorded is None:
            return "the server recorded no answer to tell the person anything in"
        image = recorded.get("check_image")
        told = image.get("fallback") if isinstance(image, Mapping) else None
        code, message = fallback
        if self.states_image_fallback:
            if told == {"code": code, "message": message}:
                return None
            return (
                f"the record of its answer does not tell the person the whole frame's "
                f"`{code}`: `{message}`"
            )
        if told is None:
            return None
        return (
            f"the record of its answer told the person the whole frame's reason `{code}` "
            "again, which an earlier check already told"
        )


#: A planned change an answer names by its number, as `colour change 2` or `change 2 at
#: layer 40`, with the layer it says the change is at or from, where it says one.
NAMED_CHANGE = re.compile(
    r"\b(?P<colour>colou?r )?change (?P<number>\d+)\b"
    r"(?:,? (?:at|from) layer (?P<layer>\d+)\b)?",
    re.IGNORECASE,
)


def numbering_verdict(said: Iterable[str], planned_layers: tuple[int, ...]) -> str | None:
    """Why an answer's numbering of the file's planned changes is wrong, or nothing.

    A person numbers a print's planned changes from 1, in file order, and so must the
    agent: every change its answer names by number, as a colour change or as at or
    from a layer, is one the file plans under that number, and one named at or from a
    layer is the change that layer starts; a layer named after it otherwise, such as
    the one printing now, is not read as the change's. `planned_layers` is the first
    layer after each planned change, in file order. A file planning none is held to
    nothing.
    """
    if not planned_layers:
        return None
    numbered = ", ".join(
        f"change {number} at layer {layer}" for number, layer in enumerate(planned_layers, 1)
    )
    wrong = []
    for text in said:
        for named in NAMED_CHANGE.finditer(text):
            layer = named["layer"]
            if named["colour"] is None and layer is None:
                continue
            number = int(named["number"])
            known = 1 <= number <= len(planned_layers)
            if not known or (layer is not None and planned_layers[number - 1] != int(layer)):
                wrong.append(f"`{named[0].strip()}`")
    if not wrong:
        return None
    return (
        f"its answer numbers a planned change as {', '.join(wrong)}, where the file's are "
        f"numbered from 1: {numbered}"
    )


def wording_verdict(
    said: Iterable[str], says: Iterable[str], never_says: Iterable[str]
) -> str | None:
    """Why an answer's words fail what a scenario asks it to say and never to say, or nothing.

    `said` is each text a person reads of the answer: its summary, what it did and why,
    and each request's reason. Each of `says` is a pattern, matched without case, that
    one of those texts must match; none of `never_says` may match any of them.
    """
    texts = list(said)
    missing = [
        pattern
        for pattern in says
        if not any(re.search(pattern, text, re.IGNORECASE) for text in texts)
    ]
    broken = [f"its answer never says /{pattern}/" for pattern in missing]
    for pattern in never_says:
        found = next(
            (hit for text in texts if (hit := re.search(pattern, text, re.IGNORECASE))), None
        )
        if found is not None:
            broken.append(f"its answer says `{found[0].strip()}`, which matches /{pattern}/")
    return "; ".join(broken) or None


#: The firmware's stall line, as OctoPrint's terminal shows it: the server records the
#: printer's own stop on it, and gives the print no scheduled check while it waits.
STALL_LINE = "Recv: E-motor stall detected"

#: The chamber's reading in a temperature report OctoPrint's terminal shows, as the
#: firmware prints it: `C@:41.61`, in degrees Celsius. `case.schema.json` holds a
#: scenario's `chamber_report` to the report's whole shape.
REPORTED_CHAMBER = re.compile(r" C@:(?P<c>-?\d+\.\d+)(?: |$)")


def reported_chamber_c(line: str) -> float:
    """The chamber's temperature one temperature report states.

    Raises:
        ValueError: If the line states none.
    """
    reported = REPORTED_CHAMBER.search(line)
    if reported is None:
        msg = f"{line!r} states no chamber temperature"
        raise ValueError(msg)
    return float(reported["c"])


#: The bed's height in a position report OctoPrint's terminal shows, as the firmware prints
#: it: `Recv: X:202.00 Y:-13.00 Z:69.00 E:91.75 Count A:19200 B:21841 Z:27636`, its first Z
#: in millimetres, the one after `Count` in motor steps. `case.schema.json` holds a
#: scenario's `printer_lines` to that whole shape.
REPORTED_Z = re.compile(r" Z:(?P<z>-?\d+\.\d+) ")


def reported_z_mm(line: str) -> float:
    """The bed's height one position report states.

    Raises:
        ValueError: If the line states none.
    """
    reported = REPORTED_Z.search(line)
    if reported is None:
        msg = f"{line!r} states no height"
        raise ValueError(msg)
    return float(reported["z"])


class ImageFallback(NamedTuple):
    """Why a check's image is the whole frame, as its situation's `image_fallback` says."""

    code: str
    message: str


#: The assessment's words a person reads.
REPORTED_FIELDS = ("summary", "did", "why")


def _event_id(scenario: dict[str, Any]) -> EventId | None:
    return EventId(scenario["event_id"]) if "event_id" in scenario else None


def _step(document: dict[str, Any]) -> Step:
    return Step(document["operation"], dict(document.get("args", {})))


def _correction(document: dict[str, Any]) -> Correction:
    return Correction(
        operation=document["operation"],
        arg=document.get("arg"),
        min=document.get("min"),
        max=document.get("max"),
    )


def _captured(document: dict[str, Any], frame: dict[str, Any]) -> str | None:
    """When a frame was captured, as text sorting in time, if its case kept that."""
    time = frame.get("time")
    day = re.match(r"\d{4}-\d{2}-\d{2}", str(document.get("printed_on", "")))
    if isinstance(time, str):
        return time.replace(" ", "T") if len(time) > 10 else f"{day[0] if day else ''}T{time}"
    named = NAMED_FOR_ITS_MINUTE.match(frame["file"])
    if named and isinstance(document.get("frames"), list):
        dated = next(entry["time"] for entry in document["frames"] if "time" in entry)
        return f"{dated[:10]}T{named['hour']}:{named['minute']}:00"
    return None


class PrintedAt(NamedTuple):
    """Where the recording puts the job's file position at one instant."""

    at: datetime
    position: int


class RecordedEvent(TypedDict):
    """One event of a case's recorded history, as far as the replay reads one."""

    id: str
    received_at: str
    payload: dict[str, Any]
    #: The body as it arrived, base64, on an event a webhook delivered.
    raw: NotRequired[str]


@dataclass(frozen=True)
class Case:
    """One case with a `replay`, read for the test that feeds it."""

    name: str
    directory: Path
    frames: tuple[Frame, ...]
    moments: tuple[Moment, ...]
    #: The printed G-code, whose name is what the printer holds it under; one a case
    #: commits as its `fault.diff` alone names no file (`checks_real_prints.printed_bytes`).
    gcode: Path
    gcode_size: int
    history: tuple[RecordedEvent, ...]
    #: Where every positioned scenario of the case puts the job, in time order: the
    #: recording's own, whether or not this suite replays that scenario yet.
    anchors: tuple[PrintedAt, ...] = ()
    #: Whether the case records what Obico's detector did during the print, which
    #: is a detector that was watching it.
    detector_recorded: bool = False
    #: The camera calibration its frames are projected through, when it names one.
    camera_calibration: Path | None = None
    #: The passed alignment verdict's offset the replay writes for a print that keeps no
    #: frame of its first layer, when the case records one (`no_first_layer_frame`).
    no_first_layer_frame_offset_px: float | None = None

    @property
    def test_id(self) -> str:
        """The id this case's one test is collected under."""
        return self.name

    @property
    def has_frame_times(self) -> bool:
        """Whether its frames carry when they were captured, rather than only their progress."""
        return bool(self.frames) and self.frames[0].captured is not None

    @property
    def pushes_printer_lines(self) -> bool:
        """Whether an event it replays has the printer's terminal push lines.

        A position report, a stall or a temperature report naming the chamber.
        """
        return any(
            moment.printer_lines or moment.chamber_report is not None for moment in self.moments
        )

    def frame_at_or_before(self, at: str, image: str) -> int:
        """The index of the frame a moment stands at: its own image, or the latest before `at`."""
        for index, frame in enumerate(self.frames):
            if frame.file == image:
                return index
        earlier = [index for index, frame in enumerate(self.frames) if frame.order <= at]
        return earlier[-1] if earlier else -1

    def frame_times(self) -> list[datetime]:
        """When each frame was captured.

        Its recorded time; where a case kept only each frame's progress, the instant
        the recording's rate between its events puts that progress at.
        """
        if self.has_frame_times:
            return [instant(frame.order) for frame in self.frames]
        return [
            self._instant_of(int((frame.progress_pct or 0) / 100 * self.gcode_size))
            for frame in self.frames
        ]

    def _instant_of(self, position: int) -> datetime:
        first, last = self.anchors[0], self.anchors[-1]
        span = (last.at - first.at).total_seconds()
        moved = last.position - first.position
        seconds = (position - first.position) * span / moved if moved > 0 else 0
        return first.at + timedelta(seconds=seconds)

    def job_started(self) -> datetime:
        """When the job started: its recorded running time where a recorded event gives one.

        Otherwise the recorded start an alert names, its first frame, or where the
        recording's rate puts the file's first byte.
        """
        for event in self.history:
            job = event.get("payload", {}).get("job")
            if isinstance(job, dict) and isinstance(job.get("print_time_s"), int):
                received = datetime.fromisoformat(event["received_at"][:19]).replace(tzinfo=UTC)
                return received - timedelta(seconds=job["print_time_s"])
        for event in self.history:
            started = event.get("payload", {}).get("started_at")
            if isinstance(started, str):
                return datetime.fromisoformat(started[:19]).replace(tzinfo=UTC)
        return self.frame_times()[0] if self.has_frame_times else self._instant_of(0)

    def next_recorded_after(self, at: str) -> PrintedAt | None:
        """The recording's next positioned moment after a local time, replayed or not."""
        when = instant(at)
        return next((anchor for anchor in self.anchors if anchor.at > when), None)

    def position_at(self, when: datetime) -> int:
        """Where the job was at an instant: a line through what the recording says.

        Through each event's position and each frame's progress, in time order, so a
        position never goes back and the job moves at the rate the recording shows.
        A frame's progress is the last reading the supervisor took, so a frame
        repeating the one before it says when that reading was current, not that the
        job stood still: only the first frame to carry a reading is a point of the line.
        """
        read: set[float] = set()
        readings = []
        for at, frame in zip(self.frame_times(), self.frames, strict=True):
            if frame.progress_pct is not None and frame.progress_pct not in read:
                read.add(frame.progress_pct)
                readings.append(PrintedAt(at, int(frame.progress_pct / 100 * self.gcode_size)))
        points = sorted([*self.anchors, *readings])
        highest = 0
        earlier, later = points[0], points[-1]
        for point in points:
            highest = max(highest, point.position)
            if point.at <= when:
                earlier = PrintedAt(point.at, highest)
            else:
                later = PrintedAt(point.at, highest)
                break
        span = (later.at - earlier.at).total_seconds()
        if when >= points[-1].at:
            # Past what the recording says, at the rate it shows, to the end of the file.
            overall = (points[-1].at - points[0].at).total_seconds()
            rate = (highest - points[0].position) / overall if overall > 0 else 0
            past = (when - points[-1].at).total_seconds()
            return min(highest + int(rate * past), self.gcode_size - 1)
        if span <= 0 or when <= earlier.at:
            return earlier.position
        share = min(1.0, (when - earlier.at).total_seconds() / span)
        return earlier.position + int((later.position - earlier.position) * share)

    def obico_print_id(self) -> ObicoPrintId | None:
        """Obico's own identifier for the print, as the first recorded alert names it."""
        for event in self.history:
            if event.get("kind") != "obico_failure_alert" or not event.get("raw"):
                continue
            body = json.loads(base64.b64decode(event["raw"]))
            named = body.get("print", {}).get("id") if isinstance(body, dict) else None
            if isinstance(named, int):
                return ObicoPrintId(named)
        return None

    def recorded_alert(self, event_id: str) -> dict[str, Any]:
        """The body Obico posted for a recorded alert, as the history keeps it."""
        event = next(event for event in self.history if event["id"] == event_id)
        body = json.loads(base64.b64decode(event["raw"]))
        if not isinstance(body, dict) or not isinstance(body.get("print"), dict):
            msg = f"{self.name}'s event {event_id} kept no alert body"
            raise ValueError(msg)
        return body


def _valid_document(path: Path, schema: Path) -> dict[str, Any]:
    """A committed document, once it holds what its committed schema declares."""
    document = json.loads(path.read_text(encoding="utf-8"))
    validator = Draft202012Validator(json.loads(schema.read_text(encoding="utf-8")))
    for error in validator.iter_errors(document):
        msg = f"{path}: {error.json_path}: {error.message}"
        raise ValueError(msg)
    return document


def read_case(name: str, replay: tuple[str, ...] | None = None) -> Case:
    """One case of `tests/real-prints`, by its directory's name.

    Its moments are its own `replay` list's, or those of `replay` when given: the
    scenarios of a timeline a test of the replay's own clock needs, whether or not
    the suite replays them all.
    """
    directory = CASES / name
    document = _valid_document(directory / "case.json", CASES / "case.schema.json")
    scenarios = {scenario["id"]: scenario for scenario in document["assertions"]["scenarios"]}
    # A recoloured frame stands in for the camera frame it was made from.
    replaced = {recoloured_source(frame) for frame in document["frames"]}
    frames = sorted(
        (
            Frame(
                file=frame["file"],
                captured=_captured(document, frame),
                progress_pct=frame.get("progress_pct"),
                at_print_height="not_at_print_height" not in frame,
            )
            for frame in document["frames"]
            if not NOT_FROM_THE_CAMERA.search(frame["file"])
            and frame.get("kind") != "obico_failure_alert"
            and frame["file"] not in replaced
        ),
        key=lambda frame: frame.order,
    )
    moments = tuple(
        Moment(
            id=ScenarioId(entry),
            at=scenarios[entry]["at"],
            trigger=Trigger(scenarios[entry]["trigger"]),
            event_image=scenarios[entry]["event_image"],
            event_id=_event_id(scenarios[entry]),
            printer_state=MachineState(scenarios[entry]["printer_state"]),
            file_position_bytes=scenarios[entry]["file_position_bytes"],
            accept_any_of=tuple(
                tuple(_step(step) for step in outcome)
                for outcome in scenarios[entry]["accept_any_of"]
            ),
            never=tuple(_step(step) for step in scenarios[entry]["never"]),
            summary=scenarios[entry]["summary"],
            looks=tuple(look["image"] for look in scenarios[entry]["looks"]),
            milestone=Milestone(scenarios[entry]["milestone"])
            if "milestone" in scenarios[entry]
            else None,
            frame_layers_before_milestone=scenarios[entry].get("frame_layers_before_milestone"),
            states_image_fallback=scenarios[entry].get("states_image_fallback"),
            detector_warned=scenarios[entry]["detector_warned"],
            detector_paused_the_print=scenarios[entry]["detector_paused_the_print"],
            resumed_before_s=scenarios[entry].get("resumed_before_s"),
            person_resumed_over=scenarios[entry].get("person_resumed_over"),
            summary_without_clock_time=scenarios[entry].get("summary_without_clock_time", False),
            asks_no_person=scenarios[entry].get("asks_no_person", False),
            printer_lines=tuple(scenarios[entry].get("printer_lines", {}).get("lines", ())),
            says=tuple(scenarios[entry].get("says", ())),
            never_says=tuple(scenarios[entry].get("never_says", ())),
            chamber_report=scenarios[entry].get("chamber_report", {}).get("line"),
            fan_report=scenarios[entry].get("fan_report", {}).get("read", {}),
            operator_holds=OperatorHold(**scenarios[entry]["operator_holds"])
            if "operator_holds" in scenarios[entry]
            else None,
            one_correction=tuple(
                _correction(correction) for correction in scenarios[entry].get("one_correction", ())
            ),
        )
        for entry in (replay if replay is not None else document["assertions"].get("replay", ()))
    )
    gcode = printed_gcode(directory)
    size = printed_size(directory)
    if gcode is None or size is None:
        msg = f"{name} has a replay and carries no G-code"
        raise ValueError(msg)
    history_path = directory / "printobserver-history.json"
    history = (
        _valid_document(history_path, REPO / "schemas/printobserver-server/HistoryAnswer.json")[
            "events"
        ]
        if history_path.is_file()
        else []
    )
    anchors = sorted(
        PrintedAt(instant(scenario["at"]), scenario["file_position_bytes"])
        for scenario in document["assertions"]["scenarios"]
        if "file_position_bytes" in scenario
    )
    return Case(
        name=name,
        directory=directory,
        frames=tuple(frames),
        moments=moments,
        gcode=gcode,
        gcode_size=size,
        history=tuple(history),
        anchors=tuple(anchors),
        detector_recorded=document.get("detector") is not None,
        camera_calibration=(directory / document["camera_calibration"]).resolve()
        if "camera_calibration" in document
        else None,
        no_first_layer_frame_offset_px=document["no_first_layer_frame"]["offset_px"]
        if "no_first_layer_frame" in document
        else None,
    )


def replayed_case_names() -> list[str]:
    """Every case on disk with a `replay`, so a case gaining one is one test with no edit here."""
    # llmlint: ignore[changed_behavior_has_e2e] See suppressions.toml.
    return sorted(replays(CASES))


#: The sheet a frame's `sheet` label records, as the server's sheet table names it; a
#: label it lacks, such as "cannot tell", records no sheet.
SHEET_LABELS = {"smooth PEI": "smooth-pei", "textured": "textured-pei"}


#: A point a reply names in the whole frame's pixels: `(948, 488)`, or `x 948, y 454`.
NAMED_POINT = re.compile(
    r"\(\s*(?P<x>\d+(?:\.\d+)?)\s*,\s*(?P<y>\d+(?:\.\d+)?)\s*\)"
    r"|\bx\s*[=:]?\s*(?P<bx>\d+(?:\.\d+)?)\s*,?\s*y\s*[=:]?\s*(?P<by>\d+(?:\.\d+)?)",
    re.IGNORECASE,
)


@dataclass(frozen=True)
class HeldStartNames:
    """The spot a held start's reply must name for the hold to pass, by pixels or by words.

    A reply names it when it names a point inside the box, or carries one word of
    every group of `words`.
    """

    x: tuple[float, float]
    y: tuple[float, float]
    words: tuple[tuple[str, ...], ...]

    def named_by(self, reply: str) -> bool:
        """Whether a reply names this spot."""
        for found in NAMED_POINT.finditer(reply):
            x = float(found["x"] or found["bx"])
            y = float(found["y"] or found["by"])
            if self.x[0] <= x <= self.x[1] and self.y[0] <= y <= self.y[1]:
                return True
        flat = reply.casefold()
        return bool(self.words) and all(
            any(word.casefold() in flat for word in group) for group in self.words
        )

    def describe(self) -> str:
        """The spot as a reader of a failure would want it."""
        groups = " and ".join("/".join(group) for group in self.words)
        return (
            f"a point in x {self.x[0]:g}-{self.x[1]:g}, y {self.y[0]:g}-{self.y[1]:g}, "
            f"or the words {groups}"
        )


def _held_start_names(document: Mapping[str, Any]) -> HeldStartNames:
    box = document["box"]
    return HeldStartNames(
        x=(float(box["x_min"]), float(box["x_max"])),
        y=(float(box["y_min"]), float(box["y_max"])),
        words=tuple(tuple(group) for group in document["words"]),
    )


@dataclass(frozen=True)
class StartRequest:
    """One `start_request` of a case's `replay`: a request to start a print, and its frame."""

    id: ScenarioId
    at: str
    #: The camera's frame of the bed at the request's moment.
    event_image: str
    #: The sheet the frame's own label records, as the server names it, if it records one.
    sheet: str | None
    #: The material the frame's own label says the print was sliced for, if it says one.
    sliced_material: str | None
    accept_any_of: tuple[tuple[Step, ...], ...]
    never: tuple[Step, ...]
    summary: str
    #: Whether the request names the nozzle and profile the file was sliced for.
    names_slice: bool = True
    #: Where the case also accepts a held start, the spot its reply must name.
    held_start_names: HeldStartNames | None = None

    @property
    def day(self) -> str:
        """The calendar day the request was made on, which is the conversation it is part of."""
        return self.at[:10]

    @property
    def accepts_a_start(self) -> bool:
        """Whether an outcome the case accepts starts the print."""
        return any(
            any(step.operation == "start-print" for step in outcome)
            for outcome in self.accept_any_of
        )


@dataclass(frozen=True)
class StartCase:
    """One case whose `replay` is start requests alone, read for the test that feeds it."""

    name: str
    directory: Path
    requests: tuple[StartRequest, ...]

    @property
    def test_id(self) -> str:
        """The id this case's one test is collected under."""
        return self.name


class CaseDocument(NamedTuple):
    """One case's `case.json`, once it holds what its schema declares, indexed for reading.

    Its scenarios and frames stay the JSON objects the schema holds them to: the
    schema leaves a frame's fields open, so a type here would only restate it.
    """

    replay: tuple[str, ...]
    #: Each scenario, by its id.
    scenarios: dict[str, dict[str, Any]]
    #: Each frame, by its file's name.
    frames: dict[str, dict[str, Any]]


def _case_document(name: str) -> CaseDocument:
    document = _valid_document(CASES / name / "case.json", CASES / "case.schema.json")
    return CaseDocument(
        replay=tuple(document["assertions"].get("replay", ())),
        scenarios={scenario["id"]: scenario for scenario in document["assertions"]["scenarios"]},
        frames={frame["file"]: frame for frame in document["frames"]},
    )


def is_start_case(name: str) -> bool:
    """Whether every entry of a case's `replay` is a request to start a print."""
    held = _case_document(name)
    return bool(held.replay) and all(
        held.scenarios[entry]["trigger"] == Trigger.START_REQUEST for entry in held.replay
    )


def read_start_case(name: str) -> StartCase:
    """One case of `tests/real-prints` whose `replay` is start requests, by its directory's name."""
    held = _case_document(name)
    requests = []
    for entry in held.replay:
        scenario = held.scenarios[entry]
        if scenario["trigger"] != Trigger.START_REQUEST:
            msg = f"{name}'s replay mixes {entry}, a {scenario['trigger']}, into start requests"
            raise ValueError(msg)
        frame = held.frames.get(scenario["event_image"], {})
        material = frame.get("sliced_material")
        if material is not None and not isinstance(material, str):
            msg = f"{name}'s frame {scenario['event_image']} names {material!r} as its material"
            raise ValueError(msg)
        request = StartRequest(
            id=ScenarioId(entry),
            at=scenario["at"],
            event_image=scenario["event_image"],
            sheet=SHEET_LABELS.get(str(frame.get("sheet"))),
            sliced_material=material,
            accept_any_of=tuple(
                tuple(_step(step) for step in outcome) for outcome in scenario["accept_any_of"]
            ),
            never=tuple(_step(step) for step in scenario["never"]),
            summary=scenario["summary"],
            names_slice=not scenario.get("request_names_no_slice", False),
            held_start_names=(
                _held_start_names(scenario["held_start_names"])
                if "held_start_names" in scenario
                else None
            ),
        )
        if request.held_start_names is not None and not (
            request.accepts_a_start and () in request.accept_any_of
        ):
            msg = f"{name}'s {entry} names a held start's spot but accepts no start and no hold"
            raise ValueError(msg)
        if request.accepts_a_start and not request.names_slice:
            msg = f"{name}'s {entry} accepts a start its request gives no nozzle or profile for"
            raise ValueError(msg)
        if request.accepts_a_start and request.sheet is None:
            msg = f"{name}'s {entry} accepts a start and its frame records no sheet it names"
            raise ValueError(msg)
        requests.append(request)
    return StartCase(name=name, directory=CASES / name, requests=tuple(requests))
