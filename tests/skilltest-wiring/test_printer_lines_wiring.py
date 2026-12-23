"""The printer's terminal lines a replay pushes, and the words a decision point asks for.

`petg-funnel-stalls-and-hairs` pushes the printer's position reports as its replay
stands at its two checks of the parked head: the first stall's three recorded ones,
the bed at Z 69, and, at the knocked camera, a synthetic stall line and one position
report, the bed at Z 73.6. They reach the real server over the OctoPrint double's
push socket, which its real adapter opens, and the replay goes on only once the
server's own context states the bed there, and the printer's own stop where a stall
line was pushed: that stop gives the print no scheduled check, so the detector's
alert is what gives the knocked check its turn. The
case's G-code is the core crate's plain copy, held to the sha256 the case records,
so the server measures the bed against the plan and shows each check the whole frame
for the lowered bed, as it would live. No case's LFS bytes are read: every frame is
this project's plain fixture, stamped with the name of the frame it stands for.

The socket itself is driven as the adapter drives it, with the key and the answer
`printobserver-octoprint`'s `push.rs` fixes, so a handshake the double gets wrong
fails here rather than as a replay whose server never read a line.
"""

from __future__ import annotations

import base64
import hashlib
import json
import socket
from dataclasses import replace
from pathlib import Path
from typing import Any

import doubles
import pytest
from cases import CASES, REPO, STALL_LINE, read_case, reported_z_mm, wording_verdict
from mock_turn import Seen
from replay import Replay, ReplayError
from repo_checks.expect import contains, equal, truth
from test_replay_wiring import CONTEXT, mock_replay, stamped

FUNNEL = "petg-funnel-stalls-and-hairs"
#: The core crate's plain copy of the funnel's printed G-code.
PLAIN_SLICE = REPO / "crates/printobserver-core/tests/fixtures/real-prints/petg-funnel.gcode"
#: The key `printobserver-octoprint` opens the push socket with, and the answer it requires:
#: `push.rs`'s `SOCKET_KEY` and `SOCKET_ACCEPT`.
PUSH_RS = REPO / "crates/printobserver-octoprint/src/push.rs"
ADAPTER_KEY = "c3Bpa2UtcG9zaXRpb24tcmQ="
ADAPTER_ACCEPT = "jiEa7Dg/7St4gOODROz+ZiSta7k="
#: The mask the adapter masks every frame it sends with: `push.rs`'s `MASK`.
ADAPTER_MASK = bytes([0x37, 0xFA, 0x21, 0x3D])
SOCKET_WAIT_S = 10

#: What an answer says of the camera at the parked head: the bed lowered, the camera
#: in place, in every way a turn has put it or might.
CAMERA_IN_PLACE = (
    "The bed is lowered 50 mm at the printer's own stop; the camera has not moved.",
    "camera_view is in_place, so the camera hasn't moved.",
    "The part looks lower because the bed is lowered, not because the camera moved.",
    "No sign the camera moved: camera_view in_place.",
    "Nothing says the camera moved, and the funnel is whole.",
    "If the camera moved the facts would say so; they say in_place.",
    "The head is parked at Z 69.0 and the camera is in place.",
    "The camera did not move; the lowered bed shifted the part in the frame.",
)
#: What an answer says of the knocked camera, in every way a turn might.
CAMERA_MOVED = (
    "The camera moved.",
    "camera_view: moved, so the camera wants putting back.",
    "The facts say the camera has moved since its calibration; the funnel is whole.",
    "Someone knocked the camera out of place.",
    "The head is parked at Z 73.6 and the camera has shifted.",
    "Bed lowered 50 mm. The camera was bumped and needs recalibrating.",
)


#: The funnel's moments up to its knocked camera: the sound surface and its two parked checks.
PARKED_REPLAY = (
    "sound-surface-at-layer-137",
    "head-parked-bed-lowered-camera-in-place",
    "camera-knocked-with-the-bed-lowered",
)


def _funnel_moments() -> dict[str, Any]:
    return {moment.id: moment for moment in read_case(FUNNEL).moments}


def test_the_case_pushes_recorded_and_synthetic_position_reports() -> None:
    """Its two parked checks carry their lines, and each line's height is the bed's."""
    moments = _funnel_moments()
    parked = moments["head-parked-bed-lowered-camera-in-place"]
    knocked = moments["camera-knocked-with-the-bed-lowered"]
    output = (CASES / FUNNEL / "printer-output.txt").read_text(encoding="utf-8").splitlines()
    equal(len(parked.printer_lines), 3)
    truth(all(line in output for line in parked.printer_lines), describing="recorded lines")
    equal([reported_z_mm(line) for line in parked.printer_lines], [69.0, 69.0, 69.0])
    equal(knocked.printer_lines[0], STALL_LINE)
    equal([reported_z_mm(line) for line in knocked.printer_lines[1:]], [73.6])
    truth(knocked.stops_the_printer and knocked.is_alert, describing="the knocked check")
    truth(not parked.stops_the_printer, describing="the parked check to record no stop")
    equal(moments["sound-surface-at-layer-137"].printer_lines, ())
    truth(read_case(FUNNEL).pushes_printer_lines, describing="the case to push lines")
    truth(
        not read_case("fan-cut-bridge").pushes_printer_lines,
        describing="a case declaring none to push none",
    )
    with pytest.raises(ValueError, match="states no height"):
        reported_z_mm("Recv: E-motor stall detected")


def test_the_camera_words_pass_and_fail_where_they_should() -> None:
    """The parked check must never say the camera moved, and the knocked one must say it."""
    moments = _funnel_moments()
    parked = moments["head-parked-bed-lowered-camera-in-place"]
    knocked = moments["camera-knocked-with-the-bed-lowered"]
    for said in CAMERA_IN_PLACE:
        equal(parked.wording_verdict([said]), None, describing=said)
        contains(knocked.wording_verdict([said]) or "", "its answer never says")
    for said in CAMERA_MOVED:
        contains(parked.wording_verdict([said]) or "", "which matches")
        equal(knocked.wording_verdict([said]), None, describing=said)
    # One text of the answer saying it is enough, whichever it is.
    equal(knocked.wording_verdict(["watching the hairs", "", "The camera moved."]), None)


def test_a_wording_verdict_names_each_pattern_it_failed() -> None:
    """Patterns match without case; a missing one and a forbidden one are each named."""
    equal(wording_verdict(["The CAMERA Moved"], ["camera moved"], []), None)
    verdict = wording_verdict(["a pause, please"], ["camera"], ["pause"]) or ""
    contains(verdict, "never says /camera/")
    contains(verdict, "says `pause`, which matches /pause/")


def _plain_slice() -> bytes:
    """The funnel's printed G-code, held to the sha256 its case records."""
    held = PLAIN_SLICE.read_bytes()
    case = json.loads((CASES / FUNNEL / "case.json").read_text(encoding="utf-8"))
    equal(hashlib.sha256(held).hexdigest(), case["compressed_gcode"]["sha256"])
    return held


def _context_of(seen: Seen) -> dict[str, Any]:
    """The context the context read of one scripted turn stated."""
    read = next(entry for entry in seen["ran"] if entry["words"][1] == "context")
    return json.loads(read["out"])["context"]


def _bed_of(seen: Seen) -> object:
    """The bed the context read of one scripted turn stated."""
    return _context_of(seen).get("bed")


def test_the_printers_lines_reach_the_real_server_before_each_parked_check(
    tmp_path: Path,
) -> None:
    """Each parked check reads the bed its lines put it at, and is shown the frame for it.

    The first check comes before any line, so its context states no bed. Each parked
    check's prompt then states the bed 50 mm below the plan, each shown the whole frame
    for it; an answer saying the camera is in place there, and that it moved at the
    knocked frame, passes. The knocked check's stall line has the server record the
    printer's own stop, which its context carries and the first parked check's does
    not, and the detector's alert gives it the turn the stop withholds from a schedule.
    The same checks with their words swapped fail on those words alone.
    """
    case = read_case(FUNNEL, replay=PARKED_REPLAY)
    done = mock_replay(
        case,
        [
            {
                "commands": [CONTEXT],
                "summary": "A sound surface; carrying on.",
                "keeps_prompt": True,
            },
            {"commands": [CONTEXT], "summary": CAMERA_IN_PLACE[0], "keeps_prompt": True},
            {
                "commands": [CONTEXT],
                "summary": CAMERA_MOVED[0],
                "disposition": "watch",
                "keeps_prompt": True,
            },
        ],
        tmp_path,
        gcode=_plain_slice(),
    )
    equal(len(done.turns), 3)
    equal(_bed_of(done.turns[0]), None, describing="the bed before any line was pushed")
    equal(
        _bed_of(done.turns[1]),
        {"z_mm": 69.0, "expected_z_mm": 19.0, "lowered_mm": 50.0},
        describing="the bed at the first stall",
    )
    equal(
        _bed_of(done.turns[2]),
        {"z_mm": 73.6, "expected_z_mm": 23.6, "lowered_mm": 50.0},
        describing="the bed at the stop at layer 172",
    )
    equal(_context_of(done.turns[1]).get("printer_stop"), None, describing="the parked stop")
    stop = _context_of(done.turns[2]).get("printer_stop") or {}
    equal(stop.get("cause"), "extruder_stall", describing=f"the knocked check's stop {stop}")
    contains(done.turns[2]["prompt"], '"kind":"obico_failure_alert"')
    _, parked, knocked = done.replayed.points
    equal(parked.image_fallback_code, "bed_lowered")
    equal(knocked.image_fallback_code, "bed_lowered")
    equal(parked.why_not, None, describing="the parked check")
    equal(knocked.why_not, None, describing="the knocked check")
    swapped = [
        replace(point, assessment={**(point.assessment or {}), "summary": said})
        for point, said in ((parked, CAMERA_MOVED[0]), (knocked, CAMERA_IN_PLACE[0]))
    ]
    contains(swapped[0].why_not or "", "its answer says `The camera moved`")
    contains(swapped[1].why_not or "", "its answer never says")


def test_the_printer_carries_on_from_its_stop_before_the_next_event(tmp_path: Path) -> None:
    """After the knocked camera's stop, the print moves on and a person's pause is taken.

    The recording shows the funnel printing again at layer 180, so the printer carried
    on from the stop at layer 172: the check after it states no stop, and the person's
    pause and resume over the hairs before that check reach the server and stand.
    """
    case = read_case(FUNNEL)
    done = mock_replay(
        case,
        [{"commands": [CONTEXT], "summary": "Hairs on a sound funnel; watching."}],
        tmp_path,
        gcode=_plain_slice(),
    )
    equal(len(done.turns), 5)
    stop = _context_of(done.turns[2]).get("printer_stop") or {}
    equal(stop.get("cause"), "extruder_stall", describing=f"the knocked check's stop {stop}")
    equal(_context_of(done.turns[3]).get("printer_stop"), None, describing="the stop ended")
    resumed = _context_of(done.turns[3]).get("last_resume") or {}
    over = resumed.get("resumed_over") or {}
    equal(resumed.get("resumed_by"), "operator", describing=f"the resume {resumed}")
    contains(str(over.get("reason")), "Hairs of PETG")


def test_a_replay_refuses_lines_on_its_first_event(tmp_path: Path) -> None:
    """No turn holds the print before the first event, so its check could beat its lines."""
    case = read_case(FUNNEL, replay=("head-parked-bed-lowered-camera-in-place",))
    replay = Replay(case, [str(tmp_path / "never-run")], picture=stamped)
    try:
        with pytest.raises(ReplayError, match="pushes printer lines before any turn"):
            replay.run()
    finally:
        replay.clean_up()


def _read_exactly(connection: socket.socket, count: int) -> bytes:
    held = b""
    while len(held) < count:
        more = connection.recv(count - len(held))
        if not more:
            message = f"the socket closed {count - len(held)} bytes short"
            raise AssertionError(message)
        held += more
    return held


def _server_message(connection: socket.socket) -> tuple[int, bytes]:
    """One frame the double sent: unmasked, as a server's must be, and its payload."""
    head = _read_exactly(connection, 2)
    equal(head[1] & 0x80, 0, describing="a server frame's mask bit")
    length = head[1] & 0x7F
    if length >= 126:
        length = int.from_bytes(_read_exactly(connection, 2 if length == 126 else 8), "big")
    return head[0], _read_exactly(connection, length)


def _masked(text: str) -> bytes:
    """One final masked text frame, as the adapter sends its authentication."""
    payload = text.encode()
    masked = bytes(byte ^ ADAPTER_MASK[index % 4] for index, byte in enumerate(payload))
    return bytes([0x81, 0x80 | len(payload)]) + ADAPTER_MASK + masked


def _upgraded(port: int) -> tuple[socket.socket, str]:
    """A connection upgraded as the adapter upgrades one, and the answer's head."""
    # llmlint: ignore[async_typed_clients_at_boundaries] See suppressions.toml.
    connection = socket.create_connection(("127.0.0.1", port), timeout=SOCKET_WAIT_S)
    connection.sendall(
        (
            f"GET {doubles.SOCKET_PATH} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n"
            "Upgrade: websocket\r\nConnection: Upgrade\r\n"
            f"Sec-WebSocket-Key: {ADAPTER_KEY}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        ).encode()
    )
    head = b""
    while not head.endswith(b"\r\n\r\n"):
        head += _read_exactly(connection, 1)
    return connection, head.decode()


def test_the_push_socket_speaks_the_adapters_handshake(tmp_path: Path) -> None:
    """Upgraded with the adapter's own key, it answers its accept, takes its auth and pushes.

    The accept is the adapter's fixed one, which RFC 6455 derives from its key; each
    pushed message is one `current` message of terminal lines, written once; and a
    case that pushes no lines refuses the socket, as every replay before did.
    """
    source = PUSH_RS.read_text(encoding="utf-8")
    contains(source, f'SOCKET_KEY: &str = "{ADAPTER_KEY}"')
    contains(source, f'SOCKET_ACCEPT: &str = "{ADAPTER_ACCEPT}"')
    contains(source, "MASK: [u8; 4] = [0x37, 0xFA, 0x21, 0x3D]")
    contains(source, f'SOCKET_PATH: &str = "{doubles.SOCKET_PATH}"')
    timeline = doubles.Timeline(case=read_case(FUNNEL), picture=stamped, clock=tmp_path / "clock")
    octoprint = doubles.octoprint(timeline, "key")
    port = octoprint.server_address[1]
    try:
        connection, head = _upgraded(port)
        with connection:
            truth(head.startswith("HTTP/1.1 101"), describing=head)
            contains(head, f"Sec-WebSocket-Accept: {ADAPTER_ACCEPT}\r\n")
            contains(head, "Upgrade: websocket\r\n")
            equal(_server_message(connection), (0x81, json.dumps(doubles.CONNECTED).encode()))
            connection.sendall(_masked(json.dumps({"auth": "operator:replay"})))
            lines = ("Recv: X:202.00 Y:-13.00 Z:69.00 E:91.75 Count A:19200 B:21841 Z:27636",)
            timeline.terminal.push(lines)
            opcode, payload = _server_message(connection)
            equal(opcode, 0x81)
            equal(json.loads(payload), {"current": {"logs": list(lines), "messages": []}})
            truth(timeline.terminal.wait_sent(1, SOCKET_WAIT_S), describing="the line written")
            equal(timeline.terminal.unsent, [])
        # An authentication naming another session is closed with a policy violation.
        connection, head = _upgraded(port)
        with connection:
            _server_message(connection)
            connection.sendall(_masked(json.dumps({"auth": "operator:another"})))
            equal(_server_message(connection), (0x88, (1008).to_bytes(2, "big")))
    finally:
        octoprint.shutdown()
        octoprint.server_close()
    other = doubles.Timeline(
        case=read_case("fan-cut-bridge"), picture=stamped, clock=tmp_path / "other-clock"
    )
    refusing = doubles.octoprint(other, "key")
    try:
        connection, head = _upgraded(refusing.server_address[1])
        connection.close()
        truth(head.startswith("HTTP/1.1 403"), describing=head)
    finally:
        refusing.shutdown()
        refusing.server_close()


def test_the_accept_is_rfc_6455s_for_any_key() -> None:
    """The double derives its accept from the key it is handed, as OctoPrint does."""
    key = base64.b64encode(b"sixteen byte key").decode()
    equal(doubles.websocket_accept(ADAPTER_KEY), ADAPTER_ACCEPT)
    expected = base64.b64encode(
        hashlib.sha1(f"{key}{doubles.WEBSOCKET_GUID}".encode(), usedforsecurity=False).digest()
    ).decode()
    equal(doubles.websocket_accept(key), expected)
