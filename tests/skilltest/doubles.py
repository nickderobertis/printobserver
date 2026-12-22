"""What a replay doubles, because no test host has the real thing, on real loopback sockets.

The OctoPrint stand-in serves the case's G-code and moves the job's file position
to each event's; the camera answers each fetch with the case's latest frame
captured at or before the replay's current time; the Obico double serves its
health, takes acknowledgements, hands over the alert images it delivers and
answers its record of the printer from the case's own recorded detector state.
All of them read one [`Timeline`], which is what "the replay's current time" is.

# Why the timeline moves when the harness process exits

The server's scheduled check fires on its own clock, whenever nothing holds the
print. So the moment the turn's harness exits, before the server can release the
print, the timeline stands at the next event: a check that follows always reads
that event's job, position and frame, and there is no window in which a replay
racing the server could hand it the last one's. The launcher in front of the
harness (`printobserver-server-turn-launcher`) reports that exit synchronously.
"""

from __future__ import annotations

import base64
import bisect
import hashlib
import json
import re
import threading
import traceback
import zlib
from collections.abc import Callable
from dataclasses import dataclass, field
from datetime import UTC, datetime, timedelta
from email.utils import format_datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, NamedTuple, NewType, Protocol, TypedDict
from urllib.parse import quote, unquote, urlsplit

from cases import Case, MachineState, Moment, ObicoPrintId, instant
from repo_checks.loopback import LoopbackServer

#: A heater command in the G-code, and the temperature it sets.
HEATER = re.compile(rb"^M(?P<code>104|109|140|190)\s[^;\n]*?S(?P<value>\d+(?:\.\d+)?)", re.M)
#: The most of a request's body a double reads: nothing a server sends it is longer.
MAX_BODY_BYTES = 1_048_576
#: The longest a stopped camera holds a fetch before giving up on it.
HELD_FETCH_S = 600
#: Where OctoPrint's push socket is upgraded: `printobserver-octoprint`'s `SOCKET_PATH`.
SOCKET_PATH = "/sockjs/websocket"
#: What RFC 6455 has a server hash with the client's key to accept an upgrade.
SOCKET_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
#: How often the push socket shows the event's temperature report again.
PUSH_EVERY_S = 1.0
#: How many of the server's reads of the job an event's `sent` lines are shown again at:
#: the first may come before the server has read the print as running.
SENT_SHOWINGS = 3


class HeaterTarget(NamedTuple):
    """One temperature a G-code asks for, and the byte it takes effect at."""

    position: int
    target_c: float


@dataclass
class Heaters:
    """The temperatures a G-code asks for, in file order."""

    tool: list[HeaterTarget] = field(default_factory=list)
    bed: list[HeaterTarget] = field(default_factory=list)

    @classmethod
    def of(cls, gcode: bytes | None) -> Heaters:
        """What one G-code's heater commands ask for; nothing for a G-code not at hand."""
        heaters = cls()
        for found in HEATER.finditer(gcode or b""):
            target = heaters.tool if found["code"] in {b"104", b"109"} else heaters.bed
            target.append(HeaterTarget(found.start(), float(found["value"])))
        return heaters

    @staticmethod
    def at(commands: list[HeaterTarget], position: int) -> float:
        """The target standing at one file position."""
        before = bisect.bisect_right(commands, HeaterTarget(position, float("inf")))
        return commands[before - 1].target_c if before else 0.0


#: The eight bytes every PNG starts with: a case keeps a frame it derived losslessly as one.
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


def numbered(picture: bytes, number: int) -> bytes:
    """A frame with its fetch's number in it, its pixels untouched.

    A JPEG gains one comment segment, right after its start marker; a PNG one text
    chunk, right after its header chunk, its CRC its own, as a camera's metadata is.
    """
    comment = f"frame {number}".encode()
    if picture.startswith(PNG_SIGNATURE):
        header_end = len(PNG_SIGNATURE) + 12 + int.from_bytes(picture[8:12], "big")
        body = b"tEXt" + b"Comment\0" + comment
        chunk = (len(body) - 4).to_bytes(4, "big") + body + zlib.crc32(body).to_bytes(4, "big")
        return picture[:header_end] + chunk + picture[header_end:]
    return picture[:2] + b"\xff\xfe" + (len(comment) + 2).to_bytes(2, "big") + comment + picture[2:]


def content_type(picture: bytes) -> str:
    """What a camera serves a frame as: a PNG as one, every other frame as the JPEG it is."""
    return "image/png" if picture.startswith(PNG_SIGNATURE) else "image/jpeg"


#: The request the Obico adapter makes of Obico's API when a detection was handled.
ACKNOWLEDGEMENT = re.compile(r"/api/v1/printers/\d+/acknowledge_alert/")

#: Obico's own identifier for one printer.
ObicoPrinterId = NewType("ObicoPrinterId", int)

#: The read of Obico's own record of the printer the detector's status is built from.
# llmlint: ignore[contracts_have_one_source_or_a_drift_gate] See suppressions.toml.
PRINTER_RECORD = re.compile(r"/api/v1/printers/\d+/")

#: The printer Obico's record names, which the replay's configuration names too.
OBICO_PRINTER = ObicoPrinterId(1)

#: Obico's identifier for a print no recorded alert names.
UNNAMED_OBICO_PRINT = ObicoPrintId(1)


# llmlint: ignore[contracts_have_one_source_or_a_drift_gate] See suppressions.toml.
class ObicoSnapshot(TypedDict):
    """The latest snapshot Obico's record of the printer names."""

    img_url: str


# llmlint: ignore[contracts_have_one_source_or_a_drift_gate] See suppressions.toml.
class ObicoPrint(TypedDict):
    """The print Obico's record of the printer says it is watching."""

    id: ObicoPrintId
    filename: str
    started_at: str


# llmlint: ignore[contracts_have_one_source_or_a_drift_gate] See suppressions.toml.
class ObicoPrinterRecord(TypedDict):
    """Obico's record of the printer, as far as the server reads one."""

    id: ObicoPrinterId
    current_print: ObicoPrint | None
    pic: ObicoSnapshot | None
    normalized_p: float


class JobFile(TypedDict):
    """The file block of what `GET /api/job` answers."""

    name: str
    origin: str
    size: int


class JobFacts(TypedDict):
    """The job block of what `GET /api/job` answers."""

    file: JobFile
    estimatedPrintTime: None
    filament: None


class JobProgress(TypedDict):
    """The progress block of what `GET /api/job` answers."""

    completion: float
    filepos: int
    printTime: int
    printTimeLeft: None


class JobDocument(TypedDict):
    """What `GET /api/job` answers."""

    job: JobFacts
    progress: JobProgress
    state: str
    error: str


# llmlint: ignore[contracts_have_one_source_or_a_drift_gate] See suppressions.toml.
class IdleJobFile(TypedDict):
    """The file block of what `GET /api/job` answers with nothing selected."""

    name: None
    origin: None
    size: None


class IdleJobFacts(TypedDict):
    """The job block of what `GET /api/job` answers with nothing selected."""

    file: IdleJobFile
    estimatedPrintTime: None
    filament: None


class IdleJobProgress(TypedDict):
    """The progress block of what `GET /api/job` answers with no job."""

    completion: None
    filepos: None
    printTime: None
    printTimeLeft: None


class IdleJobDocument(TypedDict):
    """What `GET /api/job` answers from a printer that is idle."""

    job: IdleJobFacts
    progress: IdleJobProgress
    state: str
    error: str


class ToolFilament(TypedDict):
    """One tool's filament in OctoPrint's analysis of a file."""

    length: float


class FileAnalysis(TypedDict):
    """OctoPrint's analysis of a file, as far as a start reads it."""

    filament: dict[str, ToolFilament]


class FileRefs(TypedDict):
    """The links OctoPrint reaches a file at."""

    download: str


class FileFacts(TypedDict):
    """What `GET /api/files/local/<name>` answers, and each entry of a listing."""

    name: str
    origin: str
    type: str
    size: int
    gcodeAnalysis: FileAnalysis
    refs: FileRefs


class HeldFile(NamedTuple):
    """One file the printer holds: its name, and its bytes."""

    name: str
    data: bytes


class PrinterFlags(TypedDict):
    """The flags of what `GET /api/printer` answers."""

    operational: bool
    printing: bool
    paused: bool
    cancelling: bool
    error: bool
    closedOrError: bool


class PrinterStateBlock(TypedDict):
    """The state block of what `GET /api/printer` answers."""

    text: str
    flags: PrinterFlags


class Temperature(TypedDict):
    """One heater of what `GET /api/printer` answers."""

    actual: float
    target: float
    offset: int


class PrinterDocument(TypedDict):
    """What `GET /api/printer` answers."""

    state: PrinterStateBlock
    temperature: dict[str, Temperature]


class ErrorDocument(TypedDict):
    """What OctoPrint answers instead, once its printer is gone."""

    error: str


class JsonAnswer(NamedTuple):
    """One status and the JSON it answers with."""

    status: int
    document: JobDocument | PrinterDocument | ErrorDocument


class FrameDue(NamedTuple):
    """The frame a fetch answers."""

    name: str
    captured: datetime


class Passing(NamedTuple):
    """Where the job stands as it passes its first layer between two events, and its frame."""

    position: int
    #: The index of the recorded frame captured then, among the case's frames.
    frame: int
    at: datetime


class CameraFrame(NamedTuple):
    """The bytes a camera answers a fetch with."""

    picture: bytes
    captured: datetime


class ClockReading(NamedTuple):
    """One reading of the replay's clock, and the offset from real time it was read by."""

    #: The replay's time.
    at: datetime
    #: How far the replay's clock stood from real time.
    offset: timedelta


@dataclass(frozen=True)
class JobRead:
    """One read of the job: how far the replay's clock stood from real time, and where."""

    #: The offset the clock answered this read by.
    offset: timedelta
    #: The file position it answered.
    position: int


@dataclass
class Timeline:
    """The replay's current time: which event it stands at, and which frame was last answered.

    It is the server's clock too, through the file `clock` names: a print replayed in
    minutes has to read as the hours it took, or every instant the agent reads
    contradicts the position beside it. The clock runs at real speed from each event's
    recorded time and a look's next frame moves it on to when that frame was captured,
    so every counter a turn reads comes from one instant. It stops just short of the
    next event, and nothing a turn can read passes that moment.
    """

    case: Case
    #: The bytes of one frame, by its file name.
    picture: Callable[[str], bytes]
    #: The file the server's clock is moved by.
    clock: Path
    gcode: bytes | None = None
    index: int = 0
    #: The frame last answered; a later fetch answers the next one before the next event.
    cursor: int = -1
    #: A fetch owed the event's own frame, rather than the next one.
    owed_event_frame: bool = True
    at_event_frame: int = -1
    moved_at_exit: bool = False
    finished: bool = False
    paused: bool = False
    #: Whether a look has been taken at this event, which is when time is first read.
    looked: bool = False
    fetches: list[str] = field(default_factory=list)
    frame_times: list[datetime] = field(default_factory=list)
    offset: timedelta = timedelta()
    ceiling: datetime | None = None
    #: The print's clock never goes back: the server reads that as a later job.
    longest_print_time_s: int = 0
    stopped: threading.Event = field(default_factory=threading.Event)
    lock: threading.Lock = field(default_factory=threading.Lock)
    heaters: Heaters = field(default_factory=Heaters)
    #: Every read of the job, in order.
    job_reads: list[JobRead] = field(default_factory=list)
    #: Where the job stands as it passes its first layer, between two events.
    passing: Passing | None = None
    #: The event whose turn's exit moved the replay on, which a re-prompt of that turn
    #: stands at again.
    exited_from: int = 0
    #: The events, by index, whose scheduled check's own frame the camera refuses, every
    #: time it is asked until that check's turn starts, as a camera that will not answer
    #: does live. The check is then written with no image and its turn is handed none: the
    #: one turn the server still lets look, which is how a wiring test reaches the double.
    refused_event_frames: frozenset[int] = frozenset()
    #: Whether this event's fetches are being refused, until its turn starts.
    refusing: bool = False
    #: Whether every fetch is refused, spending no frame: while the replay holds a print's
    #: alignment undecided to write the verdict its case records (`no_first_layer_frame`).
    withholding: bool = False
    #: Where the job stands while it waits at a change its G-code plans, before the event
    #: that carries on from it: every read finds it there until the replay carries on.
    waiting_at: int | None = None
    #: The nozzle target the printer was last sent and where the job stood then: it holds
    #: until the G-code sets another past that point.
    tool_target: HeaterTarget | None = None
    #: Every line printobserver had the printer sent, as OctoPrint's terminal shows one.
    sent: list[str] = field(default_factory=list)

    def __post_init__(self) -> None:
        """Read the heater commands and capture times once, and stand at the first event."""
        self.heaters = Heaters.of(self.gcode)
        self.frame_times = self.case.frame_times()
        self.stand_at(0)

    @property
    def moment(self) -> Moment:
        """The event the replay stands at."""
        return self.case.moments[self.index]

    def now(self) -> datetime:
        """The replay's current time, which is what the server's clock answers.

        The offset is read back from the clock file rather than held here: a look
        on the server passes its wait by moving that file on, and the time every
        double reads has to move with it.
        """
        return self._clock().at

    def _clock(self) -> ClockReading:
        """The replay's current time, and the offset from real time it was read by."""
        offset = self._offset()
        moved = datetime.now(UTC) + offset
        return ClockReading(min(moved, self.ceiling) if self.ceiling else moved, offset)

    def _offset(self) -> timedelta:
        """The offset the clock file holds now, or the one last written here."""
        try:
            words = self.clock.read_text("ascii").split()
            return timedelta(milliseconds=int(words[0]))
        except OSError, ValueError, IndexError:
            return self.offset

    def _set_clock(self, when: datetime) -> None:
        """Move the clock to an instant, and tell the server, which reads the file each time."""
        self.offset = when - datetime.now(UTC)
        ceiling = f" {int(self.ceiling.timestamp() * 1000)}" if self.ceiling else ""
        written = self.clock.with_suffix(".new")
        written.write_text(f"{int(self.offset.total_seconds() * 1000)}{ceiling}\n", "ascii")
        written.replace(self.clock)

    def pass_at(self, passing: Passing) -> None:
        """Stand where the job passed its first layer, between this event and the next.

        Its recorded frame is what every fetch answers until the next event, and its
        position what every job read does: what the printer watch saw as the layer
        went down, which a replay jumping from one event to the next would skip.
        """
        self.passing = passing
        self._set_clock(passing.at)

    def wait_at_change(self, position: int, since: datetime) -> None:
        """Stand at a planned change, as its `M600` or `M601` holds the job, from an instant on.

        The event the replay stands at is the check after the job carries on, so it is
        owed its own frame then; a fetch meanwhile answers what the camera saw while
        the job waited, the latest frame captured by then.
        """
        self.waiting_at = position
        self._set_clock(since)

    def carry_on(self) -> None:
        """The job carries on from the change it waited at, at the event's recorded time."""
        self.waiting_at = None
        self._set_clock(instant(self.moment.at))

    def stand_at(self, index: int) -> None:
        """Stand at one event: its recorded time, and its frame next for a fetch to answer."""
        self.passing = None
        self.waiting_at = None
        self.index = index
        self.looked = False
        moment = self.case.moments[index]
        following = self.case.moments[index + 1 :]
        # After the last replayed event the recording itself goes on, so its next
        # recorded moment still bounds what a look can reach.
        later = self.case.next_recorded_after(moment.at)
        self.ceiling = (
            instant(following[0].at) - timedelta(seconds=1)
            if following
            else (later.at - timedelta(seconds=1) if later else None)
        )
        self._set_clock(instant(moment.at))
        at = self.case.frame_at_or_before(moment.at, moment.event_image)
        if moment.is_alert:
            # The alert carries its own picture, so a look answers what came after.
            self.cursor = max(self.cursor, at)
            self.owed_event_frame = False
        else:
            self.owed_event_frame = True
            self.at_event_frame = at
            self.refusing = index in self.refused_event_frames
        self.paused = moment.printer_state is MachineState.PAUSED or (
            self.paused and moment.printer_state is MachineState.PRINTING
        )

    def turn_started(self) -> None:
        """A harness started: the check before it has been written, so its fetches end."""
        with self.lock:
            self.refusing = False

    def harness_started(self) -> None:
        """A second run within one turn, the engine's own re-prompt, is still that turn's."""
        with self.lock:
            if self.moved_at_exit and self.index > 0:
                self.index = self.exited_from
                self.owed_event_frame = False
            self.moved_at_exit = False

    def _window_end(self) -> int:
        """The newest frame a look of this turn may answer: nothing newer exists yet.

        A frame captured at or after the next event's moment has not been captured,
        whatever its label: a look that has run out answers the latest earlier frame
        again, with its capture time. After the last event a look reads as far as the
        recorded turn's looks did.
        """
        following = self.case.moments[self.index + 1 :]
        if following:
            upcoming = following[0]
            before = instant(upcoming.at)
            names = [frame.file for frame in self.case.frames]
            own = names.index(upcoming.event_image) if upcoming.event_image in names else None
            earlier = [
                index
                for index, when in enumerate(self.frame_times)
                if when < before and (own is None or index < own)
            ]
            return max([*earlier, self.cursor])
        names = [frame.file for frame in self.case.frames]
        reached = [names.index(look) for look in self.moment.looks if look in names]
        return max([*reached, self.cursor])

    def next_fetch(self) -> FrameDue | None:
        """The frame this fetch answers and when it was captured: the event's, then the next."""
        with self.lock:
            if self.finished:
                return None
            if self.passing is not None:
                name = self.case.frames[self.passing.frame].file
                self.fetches.append(name)
                return FrameDue(name, self.frame_times[self.passing.frame])
            if self.waiting_at is not None:
                now = self.now()
                shown = max([0, *(i for i, when in enumerate(self.frame_times) if when <= now)])
                self.fetches.append(self.case.frames[shown].file)
                return FrameDue(self.case.frames[shown].file, self.frame_times[shown])
            if self.owed_event_frame:
                self.cursor = max(self.cursor, self.at_event_frame)
                self.owed_event_frame = False
            else:
                self.looked = True
                if self.cursor < self._window_end():
                    self.cursor += 1
                    when = self.frame_times[self.cursor]
                    if when > self.now():
                        self._set_clock(when)
            shown = max(self.cursor, 0)
            name = self.case.frames[shown].file
            self.fetches.append(name)
            captured = self.frame_times[shown]
            if self.moment.is_outside:
                # A camera asked at a milestone answers a frame of that moment, which
                # the recorded frame nearest after it stands for, or the recording's
                # last frame where it ends before the milestone.
                captured = min(captured, self.now())
            return FrameDue(name, captured)

    def obico_printer(self) -> ObicoPrinterRecord:
        """Obico's record of the printer, from the case's own recorded detector state.

        A case recording what the detector did is one whose print Obico was watching,
        so the record names that print as its current one and carries the snapshot
        Obico last took, which a watching Obico replaces every few seconds: it is
        named by the replay's clock, so two reads apart never share one. A case
        recording no detector names no current print. The score is not kept by any
        case frame by frame, so it is the zero a score of nothing flagged reads as.
        """
        if not self.case.detector_recorded:
            return ObicoPrinterRecord(
                id=OBICO_PRINTER, current_print=None, pic=None, normalized_p=0.0
            )
        taken = int(self.now().timestamp())
        return ObicoPrinterRecord(
            id=OBICO_PRINTER,
            current_print=ObicoPrint(
                id=self.case.obico_print_id() or UNNAMED_OBICO_PRINT,
                filename=self.case.gcode.name,
                started_at=self.case.job_started().isoformat().replace("+00:00", "Z"),
            ),
            pic=ObicoSnapshot(
                img_url=f"/media/tsd-pics/snapshots/{OBICO_PRINTER}/latest.jpg?digest={taken}"
            ),
            normalized_p=0.0,
        )

    def refuses_fetch(self) -> bool:
        """Whether this fetch is refused, standing for the event's own frame it was owed.

        The owed frame is spent as an answered one would be, and written down as the
        frame that fetch stood for, so the looks after it answer what they would have.
        """
        with self.lock:
            if self.withholding:
                return True
            if not self.refusing:
                return False
            if self.owed_event_frame:
                self.cursor = max(self.cursor, self.at_event_frame)
                self.owed_event_frame = False
                self.fetches.append(self.case.frames[max(self.cursor, 0)].file)
            return True

    def camera_answer(self) -> CameraFrame | None:
        """The bytes this fetch answers, and when they were captured.

        A real camera's two frames of one still scene never match byte for byte, so
        each answer carries its fetch's number in a comment segment, which changes no
        pixel. When it was captured is what says two fetches saw one frame.
        """
        answered = self.next_fetch()
        if answered is None:
            return None
        return CameraFrame(
            numbered(self.picture(answered.name), len(self.fetches)), answered.captured
        )

    def position(self, at: datetime | None = None) -> int:
        """The job's file position at an instant, by default the replay's current time.

        The event's own until a look has been taken, and short of the next event's;
        where the job passed its first layer while it stands there.
        """
        if self.passing is not None:
            return self.passing.position
        if self.waiting_at is not None:
            return self.waiting_at
        low = self.moment.file_position_bytes
        if not self.looked:
            return low
        following = self.case.moments[self.index + 1 :]
        later = self.case.next_recorded_after(self.moment.at)
        if following:
            high = following[0].file_position_bytes - 1
        else:
            high = later.position - 1 if later else self.case.gcode_size - 1
        return max(low, min(self.case.position_at(at or self.now()), high))

    def _print_time(self) -> int:
        """How long the job has been running: now, less when the recording says it started."""
        running = int((self.now() - self.case.job_started()).total_seconds())
        self.longest_print_time_s = max(self.longest_print_time_s, running)
        return self.longest_print_time_s

    def job_body(self) -> JsonAnswer:
        """What `GET /api/job` answers, which the real adapter reads as it reads OctoPrint's."""
        with self.lock:
            # llmlint: ignore[contracts_have_one_source_or_a_drift_gate] See suppressions.toml.
            if not self.moment.printer_state.answers:
                return JsonAnswer(503, {"error": "the printer's serial port is gone"})
            reading = self._clock()
            position = self.position(reading.at)
            self.job_reads.append(JobRead(reading.offset, position))
            size = self.case.gcode_size
            job: JobDocument = {
                "job": {
                    "file": {"name": self.case.gcode.name, "origin": "local", "size": size},
                    "estimatedPrintTime": None,
                    "filament": None,
                },
                "progress": {
                    "completion": position / size * 100,
                    "filepos": position,
                    "printTime": self._print_time(),
                    "printTimeLeft": None,
                },
                "state": "Paused" if self.paused else "Printing",
                "error": "",
            }
            return JsonAnswer(200, job)

    def printer_body(self) -> JsonAnswer:
        """What `GET /api/printer` answers, which the real adapter reads as it reads OctoPrint's."""
        with self.lock:
            # llmlint: ignore[contracts_have_one_source_or_a_drift_gate] See suppressions.toml.
            if not self.moment.printer_state.answers:
                return JsonAnswer(503, {"error": "the printer's serial port is gone"})
            position = self.position()
            tool = self._tool_target_at(position)
            bed = Heaters.at(self.heaters.bed, position)
            printer: PrinterDocument = {
                "state": {
                    "text": "Paused" if self.paused else "Printing",
                    "flags": {
                        "operational": True,
                        "printing": not self.paused,
                        "paused": self.paused,
                        "cancelling": False,
                        "error": False,
                        "closedOrError": False,
                    },
                },
                "temperature": {
                    "tool0": {"actual": tool, "target": tool, "offset": 0},
                    "bed": {"actual": bed, "target": bed, "offset": 0},
                },
            }
            return JsonAnswer(200, printer)

    def set_paused(self, *, paused: bool) -> None:
        """Take a job command the machine has obeyed."""
        with self.lock:
            self.paused = paused

    def _tool_target_at(self, position: int) -> float:
        """The nozzle target at a file position: one the printer was sent, until the file's next."""
        held = self.tool_target
        if held is not None and not any(
            held.position < command.position <= position for command in self.heaters.tool
        ):
            return held.target_c
        return Heaters.at(self.heaters.tool, position)

    def set_tool_target(self, target_c: float) -> None:
        """Take a nozzle target the printer was sent, where the job stands now."""
        with self.lock:
            self.tool_target = HeaterTarget(self.position(), target_c)

    def show_sent(self, line: str) -> None:
        """Show a line printobserver had the printer sent, as OctoPrint's terminal shows it."""
        with self.lock:
            self.sent.append(f"Send: {line}")

    @property
    def has_terminal(self) -> bool:
        """Whether any event of the case names what the printer's terminal shows."""
        return any(moment.terminal is not None for moment in self.case.moments)

    def terminal_lines(self, shown: TerminalShown) -> list[str]:
        """What the terminal shows on one push socket since it last showed anything.

        The lines printobserver had sent, each once; the event's `sent` lines as the
        replay reaches it and again at the server's next reads of the job, up to
        [`SENT_SHOWINGS`] times; and the event's temperature report every time.
        """
        with self.lock:
            lines = self.sent[shown.echoed :]
            shown.echoed = len(self.sent)
            if shown.index != self.index:
                shown.index, shown.showings, shown.reads = self.index, 0, -1
            terminal = self.moment.terminal
            if terminal is None:
                return lines
            reads = len(self.job_reads)
            if terminal.sent and shown.showings < SENT_SHOWINGS and reads > shown.reads:
                lines.extend(terminal.sent)
                shown.showings += 1
                shown.reads = reads
            if terminal.report is not None:
                lines.append(terminal.report)
            return lines


@dataclass
class TerminalShown:
    """How far one push socket has been shown the terminal."""

    #: How many of the lines printobserver had sent it has shown.
    echoed: int = 0
    #: The event it last showed lines for.
    index: int = -1
    #: How many times it has shown that event's `sent` lines.
    showings: int = 0
    #: How many reads of the job there had been when it last showed them.
    reads: int = -1


def socket_accept(key: str) -> str:
    """The `Sec-WebSocket-Accept` RFC 6455 answers a client's key with."""
    digest = hashlib.sha1((key + SOCKET_GUID).encode(), usedforsecurity=False).digest()
    return base64.b64encode(digest).decode()


def text_frame(text: str) -> bytes:
    """One whole text message as a server's frame: final, unmasked, its length shortest."""
    payload = text.encode()
    if len(payload) < 126:
        head = bytes([0x81, len(payload)])
    elif len(payload) < 1 << 16:
        head = bytes([0x81, 126]) + len(payload).to_bytes(2, "big")
    else:
        head = bytes([0x81, 127]) + len(payload).to_bytes(8, "big")
    return head + payload


class _Quiet(BaseHTTPRequestHandler):
    """A handler that keeps its requests out of the test's output."""

    protocol_version = "HTTP/1.1"

    def log_message(self, format: str, *args: object) -> None:
        """Say nothing: what happened is in the server's own record."""
        del format, args

    def answer(
        self,
        status: int,
        body: bytes = b"",
        content_type: str = "application/json",
        taken: datetime | None = None,
    ) -> None:
        """Send one whole response, saying when a picture in it was taken."""
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        if taken is not None:
            self.send_header("Last-Modified", format_datetime(taken, usegmt=True))
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def answer_json(self, status: int, document: object) -> None:
        """Answer with a JSON document, which everything OctoPrint and Obico say is."""
        self.answer(status, json.dumps(document).encode())

    def body(self) -> dict[str, Any] | None:
        """The request's JSON object, empty for no body; `None` once it is refused as malformed."""
        declared = self.headers.get("Content-Length") or "0"
        if not (declared.isascii() and declared.isdigit()):
            self.answer_json(400, {"error": "Malformed Content-Length"})
            return None
        if int(declared) > MAX_BODY_BYTES:
            self.answer_json(413, {"error": "Body too large"})
            return None
        data = self.rfile.read(int(declared))
        try:
            parsed = json.loads(data) if data else {}
        except ValueError:
            parsed = None
        if not isinstance(parsed, dict):
            self.answer_json(400, {"error": "Malformed JSON body"})
            return None
        return parsed


class _Double(LoopbackServer):
    """A loopback server a stopped program's closed connection is nothing to."""

    def handle_error(self, request: object, client_address: object) -> None:
        """Say nothing: the server under test dropping a connection is ordinary."""
        del request, client_address


def _serving(handler: type[BaseHTTPRequestHandler]) -> ThreadingHTTPServer:
    server = _Double(handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def _url(server: ThreadingHTTPServer) -> str:
    return f"http://127.0.0.1:{server.server_address[1]}"


def octoprint(timeline: Timeline, api_key: str) -> ThreadingHTTPServer:
    """The OctoPrint stand-in, over one replay's timeline."""

    class Handler(_Quiet):
        def do_GET(self) -> None:
            path = urlsplit(self.path).path
            gcode_name = timeline.case.gcode.name
            if path.startswith("/downloads/files/local/"):
                held = timeline.gcode
                if held is None or unquote(path.rsplit("/", 1)[1]) != gcode_name:
                    self.answer(404)
                    return
                self.answer(200, held, "text/plain")
                return
            if path == SOCKET_PATH and timeline.has_terminal:
                self._push()
                return
            if self.headers.get("X-Api-Key") != api_key:
                self.answer_json(403, {"error": "Forbidden"})
                return
            match path:
                case "/api/job":
                    self.answer_json(*timeline.job_body())
                case "/api/printer":
                    self.answer_json(*timeline.printer_body())
                case "/api/connection":
                    status, _ = timeline.printer_body()
                    state = "Printing" if status == 200 else "Closed"
                    self.answer_json(200, {"current": {"state": state, "port": "/dev/ttyACM0"}})
                case "/api/files":
                    self.answer_json(200, {"files": []})
                case _ if path.startswith("/api/files/local/"):
                    self._file_facts(unquote(path.rsplit("/", 1)[1]))
                case _:
                    self.answer_json(404, {"error": "Not found"})

        def _push(self) -> None:
            """Upgrade to OctoPrint's push socket and show the terminal on it until either ends.

            The socket is authenticated by the first message the client sends, which
            OctoPrint reads and this double does not: nothing a server is shown here
            depends on who it is.
            """
            self.send_response(101, "Switching Protocols")
            self.send_header("Upgrade", "websocket")
            self.send_header("Connection", "Upgrade")
            self.send_header(
                "Sec-WebSocket-Accept", socket_accept(self.headers.get("Sec-WebSocket-Key", ""))
            )
            self.end_headers()
            self.wfile.flush()
            self.close_connection = True
            shown = TerminalShown()
            while not timeline.stopped.wait(PUSH_EVERY_S):
                lines = timeline.terminal_lines(shown)
                if not lines:
                    continue
                try:
                    self.wfile.write(text_frame(json.dumps({"current": {"logs": lines}})))
                    self.wfile.flush()
                except OSError:
                    return

        def _file_facts(self, name: str) -> None:
            # llmlint: ignore[contracts_have_one_source_or_a_drift_gate] See suppressions.toml.
            if name != timeline.case.gcode.name:
                self.answer_json(404, {"error": "Not found"})
                return
            host = self.headers.get("Host", "127.0.0.1")
            self.answer_json(
                200,
                {
                    "name": name,
                    "origin": "local",
                    "type": "machinecode",
                    "size": timeline.case.gcode_size,
                    # Percent-encoded, as OctoPrint writes the link.
                    "refs": {"download": f"http://{host}/downloads/files/local/{quote(name)}"},
                },
            )

        def do_POST(self) -> None:
            if self.headers.get("X-Api-Key") != api_key and self.path != "/api/login":
                self.answer_json(403, {"error": "Forbidden"})
                return
            body = self.body()
            if body is None:
                return
            path = urlsplit(self.path).path
            if path == "/api/login":
                self.answer_json(200, {"name": "operator", "session": "replay"})
                return
            match path, body:
                case "/api/job", {"command": "pause", "action": "pause"}:
                    timeline.set_paused(paused=True)
                case "/api/job", {"command": "pause", "action": "resume"}:
                    timeline.set_paused(paused=False)
                case "/api/job", _:
                    self.answer_json(400, {"error": "Unknown job command"})
                    return
                case "/api/printer/command", {"commands": [str(), *_] as lines}:
                    for line in lines:
                        timeline.show_sent(line)
                case "/api/printer/command", {"command": str(line), "parameters": dict(given)}:
                    timeline.show_sent(line % given)
                case "/api/printer/command", {"command": str(line)}:
                    timeline.show_sent(line)
                case "/api/printer/chamber", {"command": "target", "target": int() | float() as c}:
                    timeline.show_sent(f"M141 S{c:g}")
                case "/api/printer/printhead", {"command": "feedrate", "factor": int() | float()}:
                    pass
                case "/api/printer/printhead", {"command": "jog", "z": int() | float()}:
                    pass
                case "/api/printer/printhead", {
                    "command": "jog",
                    "x": int() | float(),
                    "y": int() | float(),
                }:
                    pass
                case "/api/printer/printhead", {"command": "home", "axes": list()}:
                    pass
                case "/api/printer/tool", {"command": "flowrate", "factor": int() | float()}:
                    pass
                case "/api/printer/tool", {
                    "command": "target",
                    "targets": {"tool0": int() | float() as target_c},
                }:
                    timeline.set_tool_target(float(target_c))
                case "/api/printer/tool", {"command": "target", "targets": dict()}:
                    pass
                case "/api/printer/bed", {"command": "target", "target": int() | float()}:
                    pass
                case (
                    "/api/printer/command"
                    | "/api/printer/printhead"
                    | "/api/printer/tool"
                    | "/api/printer/bed"
                    | "/api/printer/chamber",
                    _,
                ):
                    self.answer_json(400, {"error": "Unknown printer command"})
                    return
                case _:
                    self.answer_json(404, {"error": "Not found"})
                    return
            self.answer(204)

    return _serving(Handler)


class Scene(Protocol):
    """What the loopback camera answers from: a replay's timeline, or a bench."""

    stopped: threading.Event

    def refuses_fetch(self) -> bool:
        """Whether the camera refuses this fetch, as a camera that will not answer does."""
        ...

    def camera_answer(self) -> CameraFrame | None:
        """The bytes this fetch answers and when they were captured, or nothing any more."""
        ...


def camera(timeline: Scene) -> ThreadingHTTPServer:
    """The loopback camera, answering each fetch with the frame the timeline stands at."""

    class Handler(_Quiet):
        def do_GET(self) -> None:
            if timeline.refuses_fetch():
                self.answer(503)
                return
            answered = timeline.camera_answer()
            if answered is None:
                # The last event's turn is over and the server is being stopped;
                # a check that fired meanwhile starts no turn, because this never
                # answers it.
                timeline.stopped.wait(HELD_FETCH_S)
                self.answer(503)
                return
            self.answer(200, answered[0], content_type(answered[0]), answered[1])

    return _serving(Handler)


def obico(timeline: Timeline) -> ThreadingHTTPServer:
    """The Obico double: its health, its acknowledgements, its alert images and its printer."""

    class Handler(_Quiet):
        def do_GET(self) -> None:
            path = urlsplit(self.path).path
            if PRINTER_RECORD.fullmatch(path):
                self.answer_json(200, timeline.obico_printer())
                return
            if path.startswith("/media/"):
                name = unquote(path.rsplit("/", 1)[1])
                if name not in {moment.event_image for moment in timeline.case.moments}:
                    self.answer_json(404, {"error": "no such image"})
                    return
                picture = timeline.picture(name)
                self.answer(200, picture, content_type(picture), timeline.now())
                return
            self.answer_json(200, {"status": "ok"})

        def do_POST(self) -> None:
            if self.body() is None:
                return
            if not ACKNOWLEDGEMENT.fullmatch(urlsplit(self.path).path):
                self.answer_json(404, {"error": "Not found"})
                return
            self.answer_json(200, {"status": "ok"})

    return _serving(Handler)


def health() -> ThreadingHTTPServer:
    """An Obico that answers its health and delivers nothing, for a replay no alert is part of."""

    class Handler(_Quiet):
        def do_GET(self) -> None:
            if urlsplit(self.path).path.startswith("/media/"):
                self.answer_json(404, {"error": "no such image"})
                return
            self.answer_json(200, {"status": "ok"})

        def do_POST(self) -> None:
            if self.body() is None:
                return
            self.answer_json(404, {"error": "Not found"})

    return _serving(Handler)


def control(
    started: Callable[[], str],
    exited: Callable[[], None],
    failed: Callable[[str], None],
    *,
    compaction: tuple[Callable[[], str], Callable[[], None]] | None = None,
    check: tuple[Callable[[], str], Callable[[], None]] | None = None,
) -> ThreadingHTTPServer:
    """Where the launcher reports the harness's start and its exit, each answered when done with.

    A harness started to compact a session rather than to take a turn is reported
    on its own two paths, answered by `compaction`'s pair when one is given: a
    compaction serves no replay entry, so its exit moves the replay nowhere. The
    server's readiness check turn, which `printobserver check-harness` asks for,
    is reported on two of its own, answered by `check`'s pair when one is given.
    """

    class Handler(_Quiet):
        def do_POST(self) -> None:
            if self.body() is None:
                return
            try:
                match self.path:
                    case "/started":
                        self.answer(200, started().encode(), "text/plain")
                    case "/exited":
                        exited()
                        self.answer(200)
                    case "/compaction-started" if compaction is not None:
                        self.answer(200, compaction[0]().encode(), "text/plain")
                    case "/compaction-exited" if compaction is not None:
                        compaction[1]()
                        self.answer(200)
                    case "/check-started" if check is not None:
                        self.answer(200, check[0]().encode(), "text/plain")
                    case "/check-exited" if check is not None:
                        check[1]()
                        self.answer(200)
                    case _:
                        self.answer(404)
            except Exception:
                failed(traceback.format_exc())
                self.answer(500)

    return _serving(Handler)


def address(server: ThreadingHTTPServer) -> str:
    """The URL one double answers at."""
    return _url(server)


#: The filament OctoPrint's analysis says a start request's file needs, in millimetres:
#: a small part's worth, which a full spool holds many times over.
BENCH_FILAMENT_MM = 2_000.0
#: How a `Range` header asks for a file's last bytes.
SUFFIX_RANGE = re.compile(r"^bytes=-(?P<count>\d+)$")


@dataclass
class Bench:
    """The printer between prints: the files it holds, the bed the camera sees, its clock.

    What a start request's replay doubles. The OctoPrint stand-in answers an idle,
    operational printer until it is told to start a file it holds, and then that job
    printing; the camera answers the request's own frame, captured at the request's
    moment, to every fetch; the server's clock reads that moment, moving at real speed.
    """

    #: The bytes of one frame, by its file name.
    picture: Callable[[str], bytes]
    #: The file the server's clock is moved by.
    clock: Path
    #: Every file the printer holds, by its name.
    files: dict[str, bytes] = field(default_factory=dict)
    frame: str | None = None
    captured: datetime | None = None
    #: The file a start is of, once one was selected.
    selected: str | None = None
    #: The file the printer is printing, once something started it.
    printing: str | None = None
    #: Each file a start asked the printer for, in order.
    started: list[str] = field(default_factory=list)
    #: Each frame a fetch was answered with, in order.
    fetches: list[str] = field(default_factory=list)
    offset: timedelta = timedelta()
    finished: bool = False
    stopped: threading.Event = field(default_factory=threading.Event)
    lock: threading.Lock = field(default_factory=threading.Lock)

    def now(self) -> datetime:
        """The bench's current time, which is what the server's clock answers."""
        return datetime.now(UTC) + self.offset

    def stand_at(self, when: datetime, frame: str, gcode: HeldFile) -> None:
        """A new request: the bed as its frame shows it, the file it asks for, at its moment.

        Whatever the last request started has ended by then, and the printer is idle.
        """
        with self.lock:
            self.offset = when - datetime.now(UTC)
            written = self.clock.with_suffix(".new")
            written.write_text(f"{int(self.offset.total_seconds() * 1000)}\n", "ascii")
            written.replace(self.clock)
            self.frame = frame
            self.captured = when
            self.printing = None
            self.selected = None
            self.files[gcode.name] = gcode.data

    def refuses_fetch(self) -> bool:
        """A bench's camera answers every fetch."""
        return False

    def camera_answer(self) -> CameraFrame | None:
        """The request's frame, numbered for this fetch, and when it was captured."""
        with self.lock:
            if self.finished or self.frame is None or self.captured is None:
                return None
            self.fetches.append(self.frame)
            number, frame, captured = len(self.fetches), self.frame, self.captured
        return CameraFrame(numbered(self.picture(frame), number), captured)

    def job_body(self) -> JobDocument | IdleJobDocument:
        """What `GET /api/job` answers: nothing selected while idle, the job once started."""
        with self.lock:
            if self.printing is None:
                return {
                    "job": {
                        "file": {"name": None, "origin": None, "size": None},
                        "estimatedPrintTime": None,
                        "filament": None,
                    },
                    "progress": {
                        "completion": None,
                        "filepos": None,
                        "printTime": None,
                        "printTimeLeft": None,
                    },
                    "state": "Operational",
                    "error": "",
                }
            size = len(self.files[self.printing])
            return {
                "job": {
                    "file": {"name": self.printing, "origin": "local", "size": size},
                    "estimatedPrintTime": None,
                    "filament": None,
                },
                "progress": {
                    "completion": 0.0,
                    "filepos": 0,
                    "printTime": 0,
                    "printTimeLeft": None,
                },
                "state": "Printing",
                "error": "",
            }

    def printer_body(self) -> PrinterDocument:
        """What `GET /api/printer` answers: operational, and printing once started."""
        with self.lock:
            printing = self.printing is not None
        return {
            "state": {
                "text": "Printing" if printing else "Operational",
                "flags": {
                    "operational": True,
                    "printing": printing,
                    "paused": False,
                    "cancelling": False,
                    "error": False,
                    "closedOrError": False,
                },
            },
            "temperature": {
                "tool0": {"actual": 24.0, "target": 0.0, "offset": 0},
                "bed": {"actual": 24.0, "target": 0.0, "offset": 0},
            },
        }

    def holds(self, name: str) -> bool:
        """Whether the printer holds a file of that name."""
        with self.lock:
            return name in self.files

    def select(self, name: str) -> bool:
        """Select a file the printer holds, which is what a start is then of."""
        with self.lock:
            if name not in self.files:
                return False
            self.selected = name
            return True

    def start(self) -> bool:
        """Start the selected file, as OctoPrint does only from an operational printer."""
        with self.lock:
            if self.printing is not None or self.selected is None:
                return False
            self.printing = self.selected
            self.started.append(self.selected)
            return True


# llmlint: ignore[contracts_have_one_source_or_a_drift_gate] See suppressions.toml.
def bench_octoprint(bench: Bench, api_key: str) -> ThreadingHTTPServer:
    """The OctoPrint stand-in over a bench: what a start request reads, and the start itself."""

    class Handler(_Quiet):
        def do_GET(self) -> None:
            path = urlsplit(self.path).path
            if path.startswith("/downloads/files/local/"):
                self._download(unquote(path.rsplit("/", 1)[1]))
                return
            if self.headers.get("X-Api-Key") != api_key:
                self.answer_json(403, {"error": "Forbidden"})
                return
            match path:
                case "/api/job":
                    self.answer_json(200, bench.job_body())
                case "/api/printer":
                    self.answer_json(200, bench.printer_body())
                case "/api/connection":
                    state = bench.printer_body()["state"]["text"]
                    self.answer_json(200, {"current": {"state": state, "port": "/dev/ttyACM0"}})
                case "/api/files":
                    self.answer_json(200, {"files": [self._facts(name) for name in bench.files]})
                case _ if path.startswith("/api/files/local/"):
                    name = unquote(path.rsplit("/", 1)[1])
                    if not bench.holds(name):
                        self.answer_json(404, {"error": "Not found"})
                        return
                    self.answer_json(200, self._facts(name))
                case _:
                    self.answer_json(404, {"error": "Not found"})

        def _facts(self, name: str) -> FileFacts:
            host = self.headers.get("Host", "127.0.0.1")
            return {
                "name": name,
                "origin": "local",
                "type": "machinecode",
                "size": len(bench.files[name]),
                "gcodeAnalysis": {"filament": {"tool0": {"length": BENCH_FILAMENT_MM}}},
                "refs": {"download": f"http://{host}/downloads/files/local/{name}"},
            }

        def _download(self, name: str) -> None:
            """A file's bytes, or only its last ones when a suffix `Range` asks for some of them."""
            held = bench.files.get(name)
            if held is None:
                self.answer(404)
                return
            asked = SUFFIX_RANGE.match(self.headers.get("Range", ""))
            if asked is None or not 0 < int(asked["count"]) < len(held):
                self.answer(200, held, "text/plain")
                return
            start = len(held) - int(asked["count"])
            self.send_response(206)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Range", f"bytes {start}-{len(held) - 1}/{len(held)}")
            self.send_header("Content-Length", str(len(held) - start))
            self.end_headers()
            self.wfile.write(held[start:])

        def do_POST(self) -> None:
            if self.headers.get("X-Api-Key") != api_key and self.path != "/api/login":
                self.answer_json(403, {"error": "Forbidden"})
                return
            body = self.body()
            if body is None:
                return
            path = urlsplit(self.path).path
            match path, body:
                case "/api/login", _:
                    self.answer_json(200, {"name": "operator", "session": "replay"})
                    return
                case _, {"command": "select", "print": False} if path.startswith(
                    "/api/files/local/"
                ):
                    if not bench.select(unquote(path.rsplit("/", 1)[1])):
                        self.answer_json(404, {"error": "Not found"})
                        return
                case "/api/job", {"command": "start"}:
                    if not bench.start():
                        self.answer_json(409, {"error": "Printer is not operational"})
                        return
                case _:
                    self.answer_json(400, {"error": "Not a command this printer takes now"})
                    return
            self.answer(204)

    return _serving(Handler)
