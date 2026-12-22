#!/usr/bin/env python3
"""The scripted OctoPrint environment — one script, two modes, no container.

The printer integration tier drives a real OctoPrint, because a fake one would
prove a fake. The real printer is reached over a USB serial port, so this is a
script rather than a container: a containerized OctoPrint would be a second,
different installation beside the one that actually drives the machine.

    octoprint_env.py install   provision an instance under a state directory
    octoprint_env.py up        provision, start, and wait until it is usable
    octoprint_env.py down      stop it, leaving no process behind

Two modes, one flag apart. `--mode virtual` enables OctoPrint's own virtual
printer and connects to it, which is what the integration tier drives.
`--mode serial` connects to the device named by `--device` at the baud rate
named by `--baudrate`, which is what the real machine uses. Both modes compose
the same configuration and differ in the connection alone — the keys
`CONNECTION_KEYS` names — so the tier proves the shape the printer runs.

`up` answers on stdout with one JSON document naming the state directory, the
URL, the file it wrote the provisioned API key to, and the minimum it holds a
print for; progress goes to stderr. API authentication is left ENABLED and that
key is what the printer plugin authenticates with, so an instance that answered
without one would prove a configuration nobody runs.

Every way starting can fail is one of `FAILURE_CLASSES`, reported by name with
the next action to take. Anything outside that closed set is reported with the
underlying error's own text, because one diagnosed failure path and a bare
timeout everywhere else reads as diagnostics without being any.
"""

from __future__ import annotations

import argparse
import ctypes
import http.client
import json
import os
import re
import secrets
import shutil
import signal
import socket
import subprocess
import sys
import time
import urllib.parse
from collections.abc import Callable, Mapping
from contextlib import suppress
from dataclasses import dataclass
from pathlib import Path
from typing import IO, Any, NamedTuple, TypedDict

import yaml

# The OctoPrint release this environment provisions, and the interpreter it runs
# on. Both are pinned: an environment that resolved to whatever was newest would
# make the tier's failures depend on the day it ran. This repository's own
# Python is newer than anything OctoPrint supports, which is why the instance
# gets an interpreter and a virtual environment of its own.
OCTOPRINT_REQUIREMENT = "OctoPrint==1.11.8"
OCTOPRINT_PYTHON = "3.11"

# The pinned release's virtual printer leaves its heater simulation's `factor`
# unassigned when a heater is exactly `delta` (0.5 °C) short of its target:
# `_simulateTemps`'s nested `simulate` tests `remaining > delta` and then
# `remaining < delta`, and nothing else. The thread raising `UnboundLocalError`
# is the one answering the serial line, so the printer goes silent and OctoPrint
# takes it offline mid-print. No release fixes it, so the install replaces the
# second test with the `else` it means; `_repair_virtual_printer` applies this.
VIRTUAL_PRINTER_MODULE = ("octoprint", "plugins", "virtual_printer", "virtual.py")
HEATER_DEFECT = (
    b"                if remaining > delta:\n"
    b"                    factor = 10\n"
    b"                elif remaining < delta:\n"
    b"                    factor = remaining\n"
)
HEATER_REPAIR = (
    b"                if remaining > delta:\n"
    b"                    factor = 10\n"
    b"                else:\n"
    b"                    factor = remaining\n"
)

# The same module queues every move for a thread of its own to carry out, and
# switches between absolute and relative positioning the moment `G90` or `G91`
# arrives. So `G91`, `G0 Z-5`, `G90` — what a relative jog sends — moves Z to -5
# rather than 5 below where it was whenever the move is carried out after the
# `G90` that follows it, which a loaded host makes likely. Firmware applies a
# mode to the moves after it and to none before, so the install has each mode
# change wait for the moves already queued first.
MODE_DEFECT = (
    b"    def _gcode_G90(self, data: str) -> None:\n"
    b"        self._relative = False\n"
    b"\n"
    b"    # noinspection PyUnusedLocal\n"
    b"    def _gcode_G91(self, data: str) -> None:\n"
    b"        self._relative = True\n"
)
MODE_REPAIR = (
    b"    def _gcode_G90(self, data: str) -> None:\n"
    b"        self.buffered.join()\n"
    b"        self._relative = False\n"
    b"\n"
    b"    # noinspection PyUnusedLocal\n"
    b"    def _gcode_G91(self, data: str) -> None:\n"
    b"        self.buffered.join()\n"
    b"        self._relative = True\n"
)


class VirtualPrinterRepair(NamedTuple):
    """One defect the install repairs in the virtual printer."""

    #: What it is called in what the install says.
    name: str
    #: The source the pinned release ships.
    defect: bytes
    #: The source the install writes in its place.
    repair: bytes


VIRTUAL_PRINTER_REPAIRS = (
    VirtualPrinterRepair("heater", HEATER_DEFECT, HEATER_REPAIR),
    VirtualPrinterRepair("positioning-mode", MODE_DEFECT, MODE_REPAIR),
)

# The account the provisioned API key belongs to. OctoPrint's global API key is
# deprecated and stops working in 1.13, so the key is a user key.
ACCOUNT = "printobserver"

HOST = "127.0.0.1"
VIRTUAL_DEVICE = "VIRTUAL"
DEFAULT_BAUDRATE = 115200
DEFAULT_STATE_DIR = ".octoprint-env"

# Where `retain` keeps a failed tier's evidence unless told otherwise: outside
# the state directory, so neither a bring-down nor the next bring-up touches it,
# and at the path the integration job uploads when the tier fails.
DEFAULT_RETAIN_DIR = ".octoprint-diagnostics"

# The record `retain` writes beside the logs it kept, naming the instance.
RETAINED_RECORD = "retained.json"

# The minimum this script states the hold print keeps running for, measured from
# the moment `up` answers. The tier needs a print that is still there to be
# acted on after it has taken its own time to act; `gcode/hold.gcode` dwells for
# well over twice this, so the margin lives in the file rather than in the
# promise.
HOLD_SECONDS = 150

# The configuration keys the two modes differ in, and the only ones they may.
CONNECTION_KEYS: tuple[tuple[str, ...], ...] = (
    ("serial", "port"),
    ("serial", "baudrate"),
    ("serial", "additionalPorts"),
    ("plugins", "virtual_printer", "enabled"),
)


@dataclass(frozen=True, slots=True)
class SerialPlatform:
    r"""How one operating system names a serial device, and what opening one needs.

    A person reading a refusal is standing next to a printer, so every answer
    here is in that platform's own words: what a device is called there, where
    the ones this host has are listed, and what lets this user open one. The
    shape is deliberately no tighter than the platform itself: a Linux `udev`
    rule may link a printer under any name below `/dev`, so what is refused is a
    name the platform cannot have at all — a `COM` port on a Unix, a path on
    Windows — rather than one this script has not seen before.
    """

    name: str
    example: str
    shape: str
    listing: str
    access: str
    pattern: re.Pattern[str]

    def names(self, device: str) -> bool:
        """Whether `device` is a name a serial device can have on this platform."""
        return self.pattern.match(device) is not None

    def assignment(self, variable: str, value: str) -> str:
        """One environment variable set for one command, the way this platform's shell spells it."""
        if self is WINDOWS:
            return f"$env:{variable}='{value}';"
        return f"{variable}={value}"

    @property
    def words(self) -> dict[str, str]:
        """This platform's words, for a next action written as a template."""
        return {
            "platform": self.name,
            "example": self.example,
            "shape": self.shape,
            "listing": self.listing,
            "access": self.access,
        }


LINUX = SerialPlatform(
    name="Linux",
    example="/dev/ttyACM0",
    shape=(
        "a path under `/dev`: `/dev/ttyACM0` or `/dev/ttyUSB0` for a USB printer, or its "
        "link under `/dev/serial/by-id/`"
    ),
    listing="`ls -l /dev/serial/by-id/`",
    access="this user is in the `dialout` group",
    pattern=re.compile(r"^/dev/.+"),
)
MACOS = SerialPlatform(
    name="macOS",
    example="/dev/cu.usbmodem1101",
    shape=(
        "a path under `/dev`: `/dev/cu.usbmodem*` or `/dev/cu.usbserial-*` for a USB "
        "printer, the `cu.` device rather than the `tty.` one, which waits for a carrier"
    ),
    listing="`ls /dev/cu.*`",
    access="no other program holds it open — macOS needs no group for a serial device",
    pattern=re.compile(r"^/dev/.+"),
)
WINDOWS = SerialPlatform(
    name="Windows",
    example="COM3",
    shape="a port name, `COM3`, or the same port in the device namespace, `\\\\.\\COM3`",
    listing="Device Manager under `Ports (COM & LPT)`, or `mode` at a command prompt",
    access=(
        "no other program holds it open — a Windows port opens for one program at a time, "
        "so close any other program on it"
    ),
    pattern=re.compile(r"^(\\\\\.\\)?COM[1-9][0-9]*$", re.IGNORECASE),
)

# Every platform this script names devices for, by what `sys.platform` answers.
# Any other Unix is given the Linux answer.
SERIAL_PLATFORMS: dict[str, SerialPlatform] = {
    "linux": LINUX,
    "darwin": MACOS,
    "win32": WINDOWS,
}


def serial_platform() -> SerialPlatform:
    """How the host this script is running on names and opens a serial device."""
    return SERIAL_PLATFORMS.get(sys.platform, LINUX)


# Every way starting this environment can fail, and the next action for each.
# The set is closed: `up` reaches no other diagnosed exit, and anything outside
# it is reported with the underlying error's own text.
#
# A next action is a template over the host's own `SerialPlatform.words`, filled
# in when the failure is raised: the person reading it is beside a printer on
# this host, and `dialout` means nothing to them on a Mac.
FAILURE_CLASSES: dict[str, str] = {
    "config-unreadable": (
        "read the file the message names, fix or delete it, and run `install` again — "
        "a state directory with no config.yaml is provisioned from scratch"
    ),
    "port-in-use": (
        "pass a different `--port`, or `--port auto` to be given a free one; "
        "`ss -ltnp` names what is holding the one that was asked for"
    ),
    "serial-device-misnamed": (
        "name the device the way {platform} does, `--device {example}` for one: {listing} "
        "shows the ones this host has"
    ),
    "serial-device-unopenable": (
        "check the device name ({listing} shows what this host has), that the printer is "
        "plugged in and powered, and that {access}"
    ),
    "never-answered": (
        "read the server log the message names: OctoPrint started but never answered "
        "its own API, so its own startup output is what says why"
    ),
    "printer-not-connected": (
        "read the log the message names; in `--mode serial` check that the device is "
        "a printer speaking at `--baudrate`, and in `--mode virtual` that the bundled "
        "virtual printer plugin is enabled"
    ),
    "print-not-running": (
        "read the server log the message names: the instance accepted the upload but "
        "did not report a running print, which the tier needs to act on"
    ),
    "retain-unwritable": (
        "make the directory the message names writable by this user, or name another "
        "with `--into`, and run `retain` again before the bring-down: the instance's "
        "logs are still where it wrote them until then"
    ),
    "terminal-refused": (
        "run `up` first and name the line with `--line`: `terminal` types one line at an "
        "instance that is already answering, and `connect` reconnects its printer; the "
        "instance's own answer says why it refused either"
    ),
    "upload-refused": (
        "run `up` first and name the file with `--file`: `upload` puts a file on an "
        "instance that is already answering, and the instance's own answer says why it "
        "refused one"
    ),
}


class StartupError(Exception):
    """One of the declared failure classes, with what happened and what to do."""

    def __init__(self, failure_class: str, detail: str) -> None:
        """Name a declared class and say what happened.

        Args:
            failure_class: A key of `FAILURE_CLASSES`.
            detail: What happened, concretely enough to act on.

        Raises:
            KeyError: If the class is not one this script declares, so that an
                undeclared failure cannot be dressed up as a declared one.
        """
        self.failure_class = failure_class
        self.detail = detail
        self.next_action = FAILURE_CLASSES[failure_class].format(**serial_platform().words)
        super().__init__(f"{failure_class}: {detail}")


@dataclass(frozen=True, slots=True)
class Connection:
    """The connection one mode configures."""

    mode: str
    device: str
    baudrate: int

    @property
    def is_virtual(self) -> bool:
        """Whether this is the virtual printer rather than a serial device."""
        return self.mode == "virtual"


class Instance:
    """One OctoPrint instance under one state directory."""

    def __init__(self, state_dir: Path, connection: Connection) -> None:
        """Bind to the state directory this instance lives under."""
        self.state_dir = state_dir.resolve()
        self.connection = connection

    @property
    def venv(self) -> Path:
        """The virtual environment OctoPrint itself is installed into."""
        return self.state_dir / "venv"

    @property
    def executable(self) -> Path:
        """The `octoprint` program of that environment."""
        return environment_program(self.venv, "octoprint")

    @property
    def basedir(self) -> Path:
        """OctoPrint's own base directory: config, uploads, logs."""
        return self.state_dir / "instance"

    @property
    def config_file(self) -> Path:
        """The configuration file OctoPrint reads and rewrites."""
        return self.basedir / "config.yaml"

    @property
    def users_file(self) -> Path:
        """The account file the provisioned API key is stored in."""
        return self.basedir / "users.yaml"

    @property
    def api_key_file(self) -> Path:
        """The file the provisioned API key is written to for a caller to read."""
        return self.state_dir / "api-key"

    @property
    def account_password_file(self) -> Path:
        """The file the account's generated password is written to."""
        return self.state_dir / "account-password"

    @property
    def server_log(self) -> Path:
        """Everything the server process itself said."""
        return self.state_dir / "server.log"

    @property
    def octoprint_log(self) -> Path:
        """OctoPrint's own log, which is where the connection it opened is recorded."""
        return self.basedir / "logs" / "octoprint.log"

    @property
    def record(self) -> Path:
        """What `up` wrote about the running instance, for `down` and for callers."""
        return self.state_dir / "instance.json"


def environment_program(venv: Path, name: str) -> Path:
    """Where a virtual environment keeps one of its programs on this host.

    Windows keeps them under `Scripts`, each with an `.exe` suffix; every other
    host keeps them under `bin`, with none. Asking for `bin/octoprint` on Windows
    finds nothing, so an instance installed there would be installed again on
    every run and never started.
    """
    if sys.platform == "win32":
        return venv / "Scripts" / f"{name}.exe"
    return venv / "bin" / name


def note(message: str) -> None:
    """Say what is happening, on the stream the JSON answer is not on."""
    print(f"octoprint-env: {message}", file=sys.stderr, flush=True)


def _spawn(
    argv: list[str],
    *,
    stdout: int | IO[str] | None = None,
    stderr: int | None = None,
    start_new_session: bool = False,
) -> subprocess.Popen[str]:
    """Start a program by absolute path, never through a shell.

    Every subprocess this script starts goes through here, so `S603` has one
    reviewable site rather than one per caller, and `S607` cannot be
    reintroduced: every `argv[0]` below is an absolute path.

    Windows has no sessions. A process asked to outlive this script is started
    there in a process group of its own, detached from this script's console and
    holding none of its standard streams, so the step that started it can end
    while it keeps running.
    """
    creationflags = 0
    stdin: int | None = None
    if sys.platform == "win32" and start_new_session:
        creationflags = subprocess.CREATE_NEW_PROCESS_GROUP | subprocess.DETACHED_PROCESS
        stdin = subprocess.DEVNULL
    return subprocess.Popen(  # noqa: S603
        argv,
        text=True,
        # What `uv` and OctoPrint say is UTF-8; a Windows host's own code page
        # would refuse some of it.
        encoding="utf-8",
        stdout=stdout,
        stderr=stderr,
        stdin=stdin,
        creationflags=creationflags,
        start_new_session=start_new_session,
    )


def _run(argv: list[str], *, timeout: int = 900) -> subprocess.CompletedProcess[str]:
    """Run a program to completion and hand back everything it said."""
    process = _spawn(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    output, _ = process.communicate(timeout=timeout)
    return subprocess.CompletedProcess(argv, process.returncode, output, "")


def _uv() -> str:
    """The absolute path of `uv`, which provisions the instance's environment.

    Raises:
        FileNotFoundError: If `uv` is not on PATH.
    """
    found = shutil.which("uv")
    if found is None:
        message = "uv is not on PATH; it is what provisions the instance's environment"
        raise FileNotFoundError(message)
    return found


# ~~ provisioning


def install(instance: Instance) -> None:
    """Provision the instance, doing nothing that is already done."""
    instance.state_dir.mkdir(parents=True, exist_ok=True)
    instance.basedir.mkdir(parents=True, exist_ok=True)
    # Read first: a state directory whose configuration cannot be read is said
    # so in a second, rather than after an install that will not be used.
    read_config(instance)
    _install_octoprint(instance)
    _repair_virtual_printer(instance)
    _provision_api_key(instance)
    # Written last, because creating the account writes a configuration of its
    # own that this one is composed over.
    _write_config(instance)


def _install_octoprint(instance: Instance) -> None:
    """Put the pinned OctoPrint in the instance's own environment, once.

    Raises:
        RuntimeError: If the environment or the install does not come up, with
            everything `uv` said about why.
    """
    if instance.executable.is_file():
        note(f"{OCTOPRINT_REQUIREMENT} is already installed in {instance.venv}")
        return
    note(f"installing {OCTOPRINT_REQUIREMENT} on Python {OCTOPRINT_PYTHON} in {instance.venv}")
    created = _run([_uv(), "venv", "--python", OCTOPRINT_PYTHON, str(instance.venv)])
    if created.returncode != 0:
        message = f"could not create {instance.venv}:\n{created.stdout}"
        raise RuntimeError(message)
    installed = _run(
        [
            _uv(),
            "pip",
            "install",
            # Copied rather than hard-linked from `uv`'s cache, which every
            # environment on the host is installed from: a linked file edited in
            # place — a diagnosis trying a fix in an installed module — would
            # rewrite what every later install receives.
            "--link-mode",
            "copy",
            "--python",
            str(environment_program(instance.venv, "python")),
            OCTOPRINT_REQUIREMENT,
        ]
    )
    if installed.returncode != 0:
        message = f"could not install {OCTOPRINT_REQUIREMENT}:\n{installed.stdout}"
        raise RuntimeError(message)


def _repair_virtual_printer(instance: Instance) -> None:
    """Repair each defect `VIRTUAL_PRINTER_REPAIRS` names in the virtual printer.

    Its heater simulation can raise, and its positioning-mode change can reach
    a move queued before it; each is repaired once, and a module already
    carrying a repair keeps it.

    The repaired module is written beside the installed one and renamed over
    it, never edited in place. The environment is installed by copy, so an edit
    in place would no longer reach `uv`'s cache; the rename is kept so that an
    environment installed before that, by hard link, is repaired without
    rewriting the cached copy every other environment on the host shares.

    Raises:
        RuntimeError: If the module is not where the pinned release keeps it,
            or carries neither one of the defects nor its repair.
    """
    found = [
        path
        for path in instance.venv.glob("**/site-packages/" + "/".join(VIRTUAL_PRINTER_MODULE))
        if path.is_file()
    ]
    if len(found) != 1:
        message = (
            f"expected one {'/'.join(VIRTUAL_PRINTER_MODULE)} under {instance.venv}; "
            f"found {len(found)}"
        )
        raise RuntimeError(message)
    module = found[0]
    original = module.read_bytes()
    source = original
    repaired_names: list[str] = []
    for name, defect, repair in VIRTUAL_PRINTER_REPAIRS:
        if repair in source:
            continue
        if source.count(defect) != 1:
            message = (
                f"{module} carries neither the {name} defect {OCTOPRINT_REQUIREMENT} ships "
                f"nor its repair; re-read the virtual printer before changing the pin"
            )
            raise RuntimeError(message)
        source = source.replace(defect, repair)
        repaired_names.append(name)
    if source == original:
        return
    repaired = module.with_name(module.name + ".repaired")
    repaired.write_bytes(source)
    repaired.replace(module)
    note(f"repaired the virtual printer ({' and '.join(repaired_names)}) in {module}")


def managed_config(connection: Connection) -> dict[str, Any]:
    """The configuration this script owns, for one connection.

    Everything outside the connection is identical between the two modes: the
    first-run wizard is already answered, the API is authenticated, and every
    call OctoPrint would otherwise make to the internet is off, because a
    fixture that had to reach the internet to start would fail for reasons that
    have nothing to do with the printer.
    """
    return {
        "api": {"allowCrossOrigin": False},
        "plugins": {
            "_disabled": ["announcements", "softwareupdate", "tracking", "achievements"],
            "virtual_printer": {
                "enabled": connection.is_virtual,
                # OctoPrint's virtual printer injects four communication faults
                # by default — a resend at line 100, a resend whose answer it
                # then drops at 105, a missing line number at 110 and a
                # checksum mismatch at 115 — counted from the last `M110`, so
                # every print the tier starts and adjusts past a hundred lines
                # meets them. They exist to test OctoPrint's own serial
                # recovery, which is not what the tier proves, and a real
                # printer injects none.
                "simulated_errors": [],
            },
        },
        "serial": {
            "log": True,
            "additionalPorts": [] if connection.is_virtual else [connection.device],
            "autoconnect": True,
            "baudrate": connection.baudrate,
            "port": connection.device,
        },
        "server": {
            # `firstRun` is what makes the instance unattended: left set,
            # OctoPrint sends every caller to the browser wizard instead.
            "firstRun": False,
            "host": HOST,
            "onlineCheck": {"enabled": False},
            "pluginBlacklist": {"enabled": False},
            "pythonEolCheck": {"enabled": False},
        },
    }


def _merge(over: dict[str, Any], under: dict[str, Any]) -> dict[str, Any]:
    """`over` wins, key by key, all the way down."""
    merged = dict(under)
    for key, value in over.items():
        beneath = merged.get(key)
        if isinstance(value, dict) and isinstance(beneath, dict):
            merged[key] = _merge(value, beneath)
        else:
            merged[key] = value
    return merged


def read_config(instance: Instance) -> dict[str, Any]:
    """Read the configuration OctoPrint wrote, or nothing on a fresh directory.

    Raises:
        StartupError: If a configuration is there and cannot be read.
    """
    if not instance.config_file.is_file():
        return {}
    try:
        loaded = yaml.safe_load(instance.config_file.read_text(encoding="utf-8"))
    except (OSError, yaml.YAMLError) as error:
        raise StartupError(
            "config-unreadable", f"{instance.config_file} could not be read: {error}"
        ) from error
    if loaded is None:
        return {}
    if not isinstance(loaded, dict):
        raise StartupError(
            "config-unreadable",
            f"{instance.config_file} holds {type(loaded).__name__}, not a mapping of settings",
        )
    return loaded


def _write_config(instance: Instance) -> None:
    """Write this script's settings over whatever the instance already had."""
    merged = _merge(managed_config(instance.connection), read_config(instance))
    # The global API key. It is deprecated, it stops working in OctoPrint 1.13,
    # and this instance authenticates with the user key `install` provisioned,
    # so nothing here carries it over: leaving it would make the two modes'
    # configurations differ by a random value rather than by the connection.
    # OctoPrint generates one for itself when the server starts; it is random,
    # local to the instance, and nothing here uses it.
    api = merged.get("api")
    if isinstance(api, dict):
        api.pop("key", None)
    instance.config_file.write_text(
        yaml.safe_dump(merged, default_flow_style=False, sort_keys=True), encoding="utf-8"
    )
    note(f"configured {instance.config_file} for the {instance.connection.mode} connection")


def _provision_api_key(instance: Instance) -> str:
    """Create the account if it is absent, and give it a key if it has none.

    Raises:
        RuntimeError: If the account cannot be created or is not there after it
            has been, with everything OctoPrint said about why.
    """
    if not instance.users_file.is_file():
        note(f"creating the `{ACCOUNT}` account")
        passphrase = secrets.token_hex(16)
        created = _run(
            [
                str(instance.executable),
                "--basedir",
                str(instance.basedir),
                "user",
                "add",
                "--password",
                passphrase,
                "--admin",
                ACCOUNT,
            ],
            timeout=300,
        )
        if created.returncode != 0:
            message = f"could not create the `{ACCOUNT}` account:\n{created.stdout}"
            raise RuntimeError(message)
        # Written down rather than thrown away: this is the account a person
        # logs into the web interface with on the machine beside the printer.
        instance.account_password_file.write_text(f"{passphrase}\n", encoding="utf-8")
        instance.account_password_file.chmod(0o600)

    users = yaml.safe_load(instance.users_file.read_text(encoding="utf-8")) or {}
    account = users.get(ACCOUNT)
    if not isinstance(account, dict):
        message = f"{instance.users_file} carries no `{ACCOUNT}` account"
        raise RuntimeError(message)
    key = account.get("apikey")
    if not key:
        key = secrets.token_hex(16)
        account["apikey"] = key
        instance.users_file.write_text(yaml.safe_dump(users, sort_keys=True), encoding="utf-8")
        note(f"provisioned an API key for `{ACCOUNT}`")
    instance.api_key_file.write_text(f"{key}\n", encoding="utf-8")
    instance.api_key_file.chmod(0o600)
    return str(key)


def api_key(instance: Instance) -> str:
    """The API key this instance authenticates with."""
    return instance.api_key_file.read_text(encoding="utf-8").strip()


# ~~ the API this script talks to the instance over


def call(
    url: str,
    key: str | None,
    path: str,
    *,
    method: str = "GET",
    body: bytes | None = None,
    content_type: str | None = None,
    timeout: float = 15.0,
) -> tuple[int, object]:
    """One API call, answering with the status and the decoded body.

    A plain HTTP connection rather than a URL opener: the scheme, the host and
    the port are this script's own, so there is no URL to audit.
    """
    parts = urllib.parse.urlsplit(url)
    headers = {}
    if key is not None:
        headers["X-Api-Key"] = key
    if content_type is not None:
        headers["Content-Type"] = content_type
    # llmlint: ignore[async_typed_clients_at_boundaries] one step of a sequential bring-up
    connection = http.client.HTTPConnection(
        parts.hostname or HOST, parts.port or 80, timeout=timeout
    )
    try:
        connection.request(method, path, body=body, headers=headers)
        answer = connection.getresponse()
        return answer.status, _decode(answer.read())
    finally:
        connection.close()


def _decode(payload: bytes) -> object:
    """The body of an answer, as JSON where it is JSON and as text where it is not."""
    text = payload.decode("utf-8", errors="replace")
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return text


def multipart(fields: dict[str, str], file_name: str, content: bytes) -> tuple[bytes, str]:
    """One multipart body carrying a file and some fields, and its content type."""
    boundary = f"----printobserver{secrets.token_hex(8)}"
    parts: list[bytes] = [
        (
            f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"\r\n\r\n{value}\r\n'
        ).encode()
        for name, value in fields.items()
    ]
    parts.append(
        (
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="file"; filename="{file_name}"\r\n'
            f"Content-Type: text/plain\r\n\r\n"
        ).encode()
    )
    parts.append(content)
    parts.append(f"\r\n--{boundary}--\r\n".encode())
    return b"".join(parts), f"multipart/form-data; boundary={boundary}"


# ~~ starting, waiting and stopping


#: The port a server is told to listen on when it is to choose a free one itself.
ANY_PORT = 0

#: What reads the TCP ports a process tree is listening on. It runs under the
#: instance's own interpreter, which carries `psutil` as one of OctoPrint's own
#: dependencies, and it reads the whole tree because a Windows console-script
#: launcher starts the interpreter that listens as a child of its own.
LISTENING_PORTS = (
    "import json, sys, psutil\n"
    "root = psutil.Process(int(sys.argv[1]))\n"
    "ports = set()\n"
    "for process in [root, *root.children(recursive=True)]:\n"
    "    try:\n"
    "        connections = process.net_connections('tcp')\n"
    "    except psutil.Error:\n"
    "        continue\n"
    "    ports.update(c.laddr.port for c in connections if c.status == psutil.CONN_LISTEN)\n"
    "print(json.dumps(sorted(ports)))\n"
)


def listening_ports(venv: Path, pid: int) -> list[int]:
    """The TCP ports the process tree rooted at `pid` is listening on now.

    `venv` is the instance's environment, whose interpreter does the reading.
    """
    python = environment_program(venv, "python")
    ran = _run([str(python), "-c", LISTENING_PORTS, str(pid)], timeout=60)
    if ran.returncode != 0:
        return []
    try:
        ports = json.loads(ran.stdout)
    except json.JSONDecodeError:
        return []
    return [port for port in ports if isinstance(port, int)] if isinstance(ports, list) else []


def bound_port(instance: Instance, pid: int, timeout: float) -> int:
    """The port a server started on port zero bound for itself, once its API answers there.

    Nothing reserved the port and let it go for the server to take, so no other
    process can have taken it first. Its own API answering is what identifies
    it: OctoPrint first serves a start-up page from an intermediary server on a
    port of its own, closes that, and only then binds the one it serves on.

    Raises:
        StartupError: If the server stops, or never answers on a port it bound.
    """
    key = api_key(instance)
    deadline = time.monotonic() + timeout
    seen: list[int] = []
    while time.monotonic() < deadline:
        if not alive_after_reaping(pid):
            raise StartupError(
                "never-answered",
                f"the server exited before it answered; read {instance.server_log}",
            )
        seen = listening_ports(instance.venv, pid)
        for candidate in seen:
            try:
                # llmlint: ignore[async_typed_clients_at_boundaries] reason in suppressions.toml
                status, _ = call(f"http://{HOST}:{candidate}", key, "/api/version", timeout=5.0)
            except OSError, http.client.HTTPException:
                continue
            if status == 200:
                note(f"OctoPrint chose port {candidate} and is answering its own API there")
                return candidate
        time.sleep(1.0)
    raise StartupError(
        "never-answered",
        f"the server answered its API on none of the ports it listened on ({seen}) within "
        f"{timeout:.0f}s; read {instance.server_log}",
    )


def claim_port(port: int) -> None:
    """Refuse a port something else is already listening on.

    Raises:
        StartupError: If the port cannot be bound.
    """
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        try:
            probe.bind((HOST, port))
        except OSError as error:
            raise StartupError(
                "port-in-use", f"nothing else can listen on {HOST}:{port}: {error}"
            ) from error


def claim_device(connection: Connection) -> None:
    """Refuse a serial device this host cannot open, before anything is started.

    Two refusals, in order. A name the platform cannot have is refused by
    naming the shape it does use, because a person who typed `COM3` on a Mac
    or `/dev/ttyACM0` on Windows is told what to type instead rather than that
    a file was not found. A name it can have is then opened, by the platform's
    own means, and closed again: that is the one question that says whether
    OctoPrint will be able to open it a moment later.

    Raises:
        StartupError: If the named device is no name this platform's serial
            devices have, or cannot be opened.
    """
    if connection.is_virtual:
        return
    here = serial_platform()
    # llmlint: ignore[cli_output_contract] suppressions.toml has the reason.
    if not here.names(connection.device):
        raise StartupError(
            "serial-device-misnamed",
            f"`{connection.device}` is not how {here.name} names a serial device, which is "
            f"{here.shape}",
        )
    try:
        handle = open_device(connection.device)
    except OSError as error:
        raise StartupError(
            "serial-device-unopenable", f"{connection.device} could not be opened: {error}"
        ) from error
    os.close(handle)


def open_device(device: str) -> int:
    r"""Open a serial device the way this host opens one, answering the descriptor.

    A Unix opens the device node without becoming its controlling terminal and
    without waiting for a carrier — which on macOS a `tty.` device would do,
    and which on both is what makes an unplugged printer an error rather than a
    hang. Windows has no such flags: a port is opened by its name in the device
    namespace, `\.\COM3`, which is the only spelling every port opens under.

    Raises:
        OSError: If it cannot be opened, with the platform's own reason.
    """
    if sys.platform == "win32":
        # llmlint: ignore[async_typed_clients_at_boundaries] suppressions.toml has the reason.
        return os.open(windows_device_path(device), os.O_RDWR)
    # llmlint: ignore[async_typed_clients_at_boundaries] suppressions.toml has the reason.
    return os.open(device, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)


def windows_device_path(device: str) -> str:
    r"""The path a Windows serial device is opened by.

    A port is named `COM3`, and only the device namespace opens every one of
    them: `COM10` and above are not files at all under their bare name. A path
    already in that namespace is left as it is.
    """
    return device if device.startswith("\\\\.\\") else f"\\\\.\\{device}"


# `GetExitCodeProcess`'s answer for a process that has not exited, and the least
# access a handle needs to ask for it.
STILL_ACTIVE = 259
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000


def alive_after_reaping(pid: int) -> bool:
    """Whether a process this script started is still running, once an exited child is reaped.

    On Windows, `os.kill` with any signal ends the process rather than asking
    after it, so the question is put to the process table instead.

    Elsewhere a child of this very process that has exited is reaped here —
    the side effect the name carries — rather than counted as running: until
    it is, it stays a zombie that still answers a signal, so a stop would wait
    out its whole grace period for a server that is already gone — and macOS
    then refuses the final `killpg` to a group holding nothing but that zombie
    with `EPERM`, where Linux lets it through.
    """
    if sys.platform == "win32":
        kernel32 = ctypes.windll.kernel32
        handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
        if not handle:
            return False
        try:
            code = ctypes.c_ulong()
            if not kernel32.GetExitCodeProcess(handle, ctypes.byref(code)):
                return False
            return code.value == STILL_ACTIVE
        finally:
            kernel32.CloseHandle(handle)
    try:
        reaped, _ = os.waitpid(pid, os.WNOHANG)
    except ChildProcessError:
        reaped = 0
    if reaped == pid:
        return False
    try:
        os.kill(pid, 0)
    except OSError:
        return False
    return True


def start_server(instance: Instance, port: int) -> int:
    """Start the server in a session of its own, and answer with its process id."""
    argv = [*server_argv_prefix(instance), "--host", HOST, "--port", str(port)]
    if sys.platform != "win32" and os.geteuid() == 0:
        # Not a recommendation. A container that has nothing but root is
        # somewhere this environment has to come up anyway.
        argv.append("--iknowwhatimdoing")
    with instance.server_log.open("a", encoding="utf-8") as log:
        process = _spawn(argv, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    where = "a port of its own choosing" if port == ANY_PORT else f"port {port}"
    note(f"started OctoPrint on {HOST}, {where}, as process {process.pid}")
    return process.pid


def wait_for_api(instance: Instance, url: str, pid: int, timeout: float) -> None:
    """Answer only once the instance answers its own API.

    Raises:
        StartupError: If it never does, or stops before it does.
    """
    key = api_key(instance)
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if not alive_after_reaping(pid):
            raise StartupError(
                "never-answered",
                f"the server exited before it answered; read {instance.server_log}",
            )
        try:
            status, _ = call(url, key, "/api/version", timeout=5.0)
        except OSError, http.client.HTTPException:
            time.sleep(1.0)
            continue
        if status == 200:
            note(f"{url} is answering its own API")
            return
        time.sleep(1.0)
    raise StartupError(
        "never-answered",
        f"{url} did not answer within {timeout:.0f}s; read {instance.server_log}",
    )


def wait_for_printer(instance: Instance, url: str, timeout: float) -> str:
    """Answer only once the instance reports a connected printer.

    Raises:
        StartupError: If it never reports one.
    """
    key = api_key(instance)
    deadline = time.monotonic() + timeout
    state = "unknown"
    while time.monotonic() < deadline:
        status, body = call(url, key, "/api/connection")
        if status == 200 and isinstance(body, dict):
            state = str(body.get("current", {}).get("state", "unknown"))
            if state in {"Operational", "Printing", "Paused"}:
                note(f"the printer on {instance.connection.device} is {state.lower()}")
                return state
        time.sleep(1.0)
    raise StartupError(
        "printer-not-connected",
        f"the printer on {instance.connection.device} is `{state}` after {timeout:.0f}s; "
        f"read {instance.octoprint_log}",
    )


def hold_print(instance: Instance, url: str, timeout: float) -> str:
    """Upload the hold print, select it, start it, and see it running.

    Raises:
        StartupError: If the instance does not report a running print.
    """
    gcode = Path(__file__).resolve().parent / "gcode" / "hold.gcode"
    body, content_type = multipart(
        {"select": "true", "print": "true"}, gcode.name, gcode.read_bytes()
    )
    status, answer = call(
        url,
        api_key(instance),
        "/api/files/local",
        method="POST",
        body=body,
        content_type=content_type,
        timeout=60.0,
    )
    if status not in {200, 201}:
        raise StartupError(
            "print-not-running", f"uploading {gcode.name} was refused with {status}: {answer}"
        )

    deadline = time.monotonic() + timeout
    state = "unknown"
    while time.monotonic() < deadline:
        _, job = call(url, api_key(instance), "/api/job")
        if isinstance(job, dict):
            state = str(job.get("state", "unknown"))
            if state.startswith("Printing"):
                note(f"{gcode.name} is printing, and keeps printing for {HOLD_SECONDS}s")
                return state
        time.sleep(1.0)
    raise StartupError(
        "print-not-running",
        f"{gcode.name} was uploaded but the job is `{state}` after {timeout:.0f}s; "
        f"read {instance.server_log}",
    )


class Uploaded(TypedDict):
    """What `upload` answers: the name the file has on the instance, and where."""

    file_name: str
    origin: str


def upload(instance: Instance, gcode: Path, as_name: str | None) -> Uploaded:
    """Put one G-code file on the running instance, selecting and starting nothing.

    What a journey needs that the hold print is not: a file it names itself,
    whose moves feed filament, on the instance it is driving — and uploaded
    the moment the journey asks, so OctoPrint's own analysis of it is still to
    come. The upload is the one request this makes.

    Raises:
        StartupError: If no instance is running, or the upload was refused.
    """
    record = _already_running(instance)
    if record is None:
        raise StartupError(
            "upload-refused", f"no instance under {instance.state_dir} is answering its API"
        )
    name = as_name or gcode.name
    body, content_type = multipart({}, name, gcode.read_bytes())
    # llmlint: ignore[async_typed_clients_at_boundaries] suppressions.toml has the reason.
    status, answer = call(
        record_url(record),
        api_key(instance),
        "/api/files/local",
        method="POST",
        body=body,
        content_type=content_type,
        timeout=60.0,
    )
    if status not in {200, 201}:
        raise StartupError(
            "upload-refused", f"uploading {name} was refused with {status}: {answer}"
        )
    note(f"{name} is uploaded, and nothing is printing it")
    return Uploaded(file_name=name, origin="local")


class Typed(TypedDict):
    """What `terminal` and `connect` answer: what was asked of the instance."""

    sent: str


def at_the_terminal(instance: Instance, line: str | None) -> Typed:
    """Type one line at the running instance's terminal, or reconnect its printer.

    With no line it reconnects. What a journey needs to cause what the virtual
    printer only does when told to — a serial drop, a fatal error, a reset — and
    to bring a printer that went offline back. One request, answered by the
    instance. The `printobserver` crate's integration journey
    `every_recovery_command_is_proven_after_an_interrupted_print` drives both
    against the real virtual printer: it drops the serial connection with a
    line, and reconnects with `connect` until the printer reads operational.

    Raises:
        StartupError: If no instance is running, or it refused the request.
    """
    record = _already_running(instance)
    if record is None:
        raise StartupError(
            "terminal-refused", f"no instance under {instance.state_dir} is answering its API"
        )
    path, asked = (
        ("/api/printer/command", {"commands": [line]})
        if line is not None
        else ("/api/connection", {"command": "connect", "autoconnect": True})
    )
    # llmlint: ignore[async_typed_clients_at_boundaries] suppressions.toml has the reason.
    status, answer = call(
        record_url(record),
        api_key(instance),
        path,
        method="POST",
        body=json.dumps(asked).encode("utf-8"),
        content_type="application/json",
    )
    if status != 204:
        raise StartupError("terminal-refused", f"{path} refused {asked} with {status}: {answer}")
    return Typed(sent=line if line is not None else "connect")


def stop(instance: Instance) -> dict[str, Any]:
    """Stop whatever this state directory started, leaving no process behind."""
    if not instance.record.is_file():
        note(f"no instance is recorded under {instance.state_dir}")
        return {"state_dir": str(instance.state_dir), "stopped": False, "pid": None}
    record = json.loads(instance.record.read_text(encoding="utf-8"))
    pid = record_pid(record)
    if alive_after_reaping(pid):
        # A record outlives the process it names — across a reboot, or once the
        # id is handed to something else — so what is running under that id is
        # read before its whole session is signalled.
        command = command_of(pid)
        if not is_this_instances_server(instance, command):
            instance.record.unlink()
            note(
                f"process {pid} is not this instance's OctoPrint (it runs `{command}`); "
                f"the stale record was removed and nothing was signalled"
            )
            return {"state_dir": str(instance.state_dir), "stopped": False, "pid": pid}
        _terminate(pid)
    instance.record.unlink()
    note(f"stopped process {pid}")
    return {"state_dir": str(instance.state_dir), "stopped": True, "pid": pid}


def server_argv_prefix(instance: Instance) -> list[str]:
    """How every server this script starts begins its argv.

    The program, its base directory and the `serve` command, before the address
    it listens on.
    """
    return [str(instance.executable), "--basedir", str(instance.basedir), "serve"]


def server_command_prefix(instance: Instance) -> str:
    """The same prefix as `ps` reports a command line, words joined by spaces."""
    return " ".join(server_argv_prefix(instance))


def is_this_instances_server(instance: Instance, command: str) -> bool:
    """Whether a command line `ps` reported is this instance's own OctoPrint.

    It begins with the argv the server was started under — or, because that
    program is a console script, with the one word the kernel puts first when
    it runs the script's shebang, the interpreter, followed by that argv:
    `<python> <venv>/bin/octoprint --basedir <instance> serve ...`. The argv
    alone is the identity, since the program it names lives inside this
    instance's own state directory; a command line that merely mentions that
    directory is neither.
    """
    prefix = server_command_prefix(instance)
    _, _, after_the_interpreter = command.partition(" ")
    # llmlint: ignore[boundary_inputs_validated] the prefix runs through `serve`
    return command.startswith(prefix) or after_the_interpreter.startswith(prefix)


#: How long a process showing only its name is asked about again before its
#: command line is reported not known, and how often it is asked.
COMMAND_UNREAD_S = 10.0
COMMAND_REREAD_S = 0.05


class CommandNotKnownError(Exception):
    """The host could not yet say which program a process runs."""


def command_of(pid: int) -> str:
    """The command line a running process was started with, as the host reports it.

    `ps` everywhere it exists; on Windows, the process table read through
    PowerShell Core, whose answer quotes an argument carrying a space where `ps`
    would not, so the quotes are dropped to leave the words alone.

    Raises:
        FileNotFoundError: If the host's own means of asking is not on PATH.
        CommandNotKnownError: If the process still shows only its name once
            [`COMMAND_UNREAD_S`] has passed, which reads as not known rather
            than as another program.
    """
    if sys.platform == "win32":
        powershell = shutil.which("pwsh")
        if powershell is None:
            message = (
                "pwsh is not on PATH; install PowerShell Core to identify the recorded process"
            )
            raise FileNotFoundError(message)
        query = f"(Get-CimInstance Win32_Process -Filter 'ProcessId = {pid}').CommandLine"
        reported = _run([powershell, "-NoProfile", "-Command", query], timeout=30).stdout
        # llmlint: ignore[boundary_inputs_validated] suppressions.toml has the reason.
        return reported.strip().replace('"', "")
    ps = shutil.which("ps")
    if ps is None:
        message = "ps is not on PATH; it is what says which process a record names"
        raise FileNotFoundError(message)
    # macOS answers a process's name in parentheses while it cannot read its
    # arguments yet — a child whose exec has not finished — which says nothing
    # about which program it is, so the host is asked again until it can say.
    deadline = time.monotonic() + COMMAND_UNREAD_S
    while True:
        reported = _run([ps, "-o", "command=", "-p", str(pid)], timeout=30).stdout.strip()
        if not (reported.startswith("(") and reported.endswith(")")):
            return reported
        if time.monotonic() >= deadline:
            message = (
                f"process {pid} still shows only its name, {reported}, after "
                f"{COMMAND_UNREAD_S:g}s; which program it runs is not known yet"
            )
            raise CommandNotKnownError(message)
        time.sleep(COMMAND_REREAD_S)


def record_pid(record: object) -> int:
    """Read the positive process identifier written into an instance record.

    The record is whatever `instance.json` decoded to, narrowed here rather
    than trusted: a file somebody edited can hold any document at all.

    Raises:
        ValueError: If the record is not an object carrying a positive integer PID.
    """
    if not isinstance(record, dict):
        raise ValueError(f"instance record must be a JSON object, not {type(record).__name__}")
    value = record.get("pid")
    if isinstance(value, bool) or not isinstance(value, int) or value <= 0:
        raise ValueError(f"instance record pid must be a positive integer, not {value!r}")
    return value


def record_url(record: object) -> str:
    """Read the address written into an instance record, narrowed like its PID.

    Raises:
        ValueError: If the record does not carry an `http://host:port` address.
    """
    value = record.get("url") if isinstance(record, dict) else None
    if not isinstance(value, str):
        raise ValueError(f"instance record url must be an http://host:port address, not {value!r}")
    parts = urllib.parse.urlsplit(value)
    # An address and nothing more: no user, no path, no query, no fragment.
    # llmlint: ignore[boundary_inputs_validated] the host's spelling is the client's to refuse
    bare = parts.hostname and parts.port is not None and parts.username is None
    if parts.scheme != "http" or not bare or parts.path or parts.query or parts.fragment:
        raise ValueError(f"instance record url must be an http://host:port address, not {value!r}")
    return value


def _terminate(pid: int) -> None:
    """Signal the session the server was started in, and wait for it to go."""
    if sys.platform == "win32":
        _terminate_windows_tree(pid)
        return
    try:
        group = os.getpgid(pid)
    except OSError:
        return
    os.killpg(group, signal.SIGTERM)
    deadline = time.monotonic() + 30.0
    while time.monotonic() < deadline:
        if not alive_after_reaping(pid):
            return
        time.sleep(0.5)
    os.killpg(group, signal.SIGKILL)


def _terminate_windows_tree(pid: int) -> None:
    """End a Windows server and every process it started, and wait for it to go.

    The server was started detached, so it has no console an interrupt could be
    delivered through, and `taskkill` without `/F` asks a window to close, which
    a server has none of. So the whole tree is ended outright — which is what
    leaves no process behind.

    Raises:
        FileNotFoundError: If `taskkill` is not on PATH.
    """
    taskkill = shutil.which("taskkill")
    if taskkill is None:
        message = "taskkill is not on PATH; it is what ends the server's process tree"
        raise FileNotFoundError(message)
    _run([taskkill, "/PID", str(pid), "/T", "/F"], timeout=60)
    deadline = time.monotonic() + 30.0
    while time.monotonic() < deadline and alive_after_reaping(pid):
        time.sleep(0.5)


# ~~ the commands


def up(instance: Instance, port: int | None, *, printing: bool, timeout: float) -> dict[str, Any]:
    """Provision, start, and answer only once the instance is usable.

    Raises:
        StartupError: If it does not come up, having stopped what it started.
    """
    running = _already_running(instance)
    if running is not None:
        note(f"an instance is already running on {running['url']}")
        return running

    # Before anything is provisioned: a device that cannot be opened is not a
    # reason to install OctoPrint first.
    claim_device(instance.connection)
    install(instance)
    # Given no port, the server binds a free one itself and is asked which, so
    # no port is reserved and released for another process to take first.
    chosen = ANY_PORT if port is None else port
    if port is not None:
        claim_port(port)

    url = f"http://{HOST}:{chosen}"
    pid = start_server(instance, chosen)
    summary: dict[str, Any] = {
        "state_dir": str(instance.state_dir),
        "url": url,
        "port": chosen,
        "pid": pid,
        "mode": instance.connection.mode,
        "device": instance.connection.device,
        "baudrate": instance.connection.baudrate,
        "api_key_file": str(instance.api_key_file),
        "server_log": str(instance.server_log),
        "hold_seconds": HOLD_SECONDS,
        "printing": False,
    }
    instance.record.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")

    try:
        if port is None:
            chosen = bound_port(instance, pid, timeout)
            url = f"http://{HOST}:{chosen}"
            summary.update(url=url, port=chosen)
            instance.record.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
        wait_for_api(instance, url, pid, timeout)
        wait_for_printer(instance, url, timeout)
        if printing:
            hold_print(instance, url, timeout)
            summary["printing"] = True
    except StartupError:
        # A start that failed leaves nothing running: the diagnosis is in the
        # logs, which are files, rather than in a process nobody will stop.
        stop(instance)
        raise

    instance.record.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    return summary


def _already_running(instance: Instance) -> dict[str, Any] | None:
    """What this state directory already has running, if it still answers."""
    if not instance.record.is_file() or not instance.api_key_file.is_file():
        return None
    record = json.loads(instance.record.read_text(encoding="utf-8"))
    if not alive_after_reaping(record_pid(record)):
        return None
    try:
        # llmlint: ignore[async_typed_clients_at_boundaries] suppressions.toml has the reason.
        status, _ = call(record_url(record), api_key(instance), "/api/version", timeout=5.0)
    except OSError, http.client.HTTPException:
        return None
    return record if status == 200 else None


def summarize_install(instance: Instance) -> dict[str, Any]:
    """What `install` provisioned, for a caller to read."""
    return {
        "state_dir": str(instance.state_dir),
        "basedir": str(instance.basedir),
        "config_file": str(instance.config_file),
        "api_key_file": str(instance.api_key_file),
        "mode": instance.connection.mode,
        "device": instance.connection.device,
        "baudrate": instance.connection.baudrate,
        "hold_seconds": HOLD_SECONDS,
    }


def redactor(instance: Instance) -> Callable[[str], str]:
    """What hides this instance's own secrets, and any bearer token, from text it wrote."""
    secrets_to_hide: list[str] = [os.environ.get("PRINTOBSERVER_CREDENTIAL", "")]
    for path in (instance.api_key_file, instance.account_password_file):
        with suppress(OSError):
            secrets_to_hide.append(path.read_text(encoding="utf-8").strip())
    secrets_to_hide.sort(key=len, reverse=True)

    def redacted(text: str) -> str:
        for secret in secrets_to_hide:
            if secret:
                text = text.replace(secret, "[redacted]")
        return re.sub(r"(?i)(Bearer\s+|X-Api-Key[\s:=]+)\S+", r"\1[redacted]", text)

    return redacted


def required_logs(instance: Instance) -> dict[str, Path]:
    """The logs a failed tier's diagnosis needs, by the name each is retained under.

    What the server process said, OctoPrint's own log, and the serial log of the
    line between OctoPrint and the printer — which is where a printer going
    offline mid-tier says why.
    """
    return {
        "server.log": instance.server_log,
        "logs/octoprint.log": instance.octoprint_log,
        "logs/serial.log": instance.basedir / "logs" / "serial.log",
    }


class RetainedInstance(TypedDict):
    """The instance a retention names: where it lives, and what `up` recorded of it."""

    state_dir: str
    # The record `up` wrote while the instance ran, or None where none was left.
    record: dict[str, object] | None


class Retention(TypedDict):
    """What `retain` kept of one instance's logs, what it never wrote, and what it cannot read."""

    instance: RetainedInstance
    into: str
    retained: list[str]
    absent: list[str]
    unreadable: dict[str, str]


def retain(instance: Instance, into: Path) -> Retention:
    """Copy the instance's own logs to `into` before a teardown, naming what was absent.

    A failed tier runs this before the bring-down, so the first failing run
    keeps its evidence rather than leaving it to a rerun that may pass. Each
    required log is copied whole with this instance's secrets redacted, because
    what is kept is uploaded; a log the instance never wrote is reported absent
    by name rather than skipped, one that is there and cannot be read is
    reported unreadable with the reason rather than as never written, and a copy
    an earlier run left of either is removed so nothing stale passes for this
    run's. The instance is named by its
    state directory and by the record `up` wrote, where it wrote one.
    """
    redacted = redactor(instance)
    _writable(into.mkdir, into, parents=True, exist_ok=True)
    record: object = None
    with suppress(OSError, ValueError):
        record = json.loads(instance.record.read_text(encoding="utf-8"))
    named = RetainedInstance(
        state_dir=str(instance.state_dir.resolve()),
        record=record if isinstance(record, dict) else None,
    )
    retained: list[str] = []
    absent: list[str] = []
    unreadable: dict[str, str] = {}
    for name, source in required_logs(instance).items():
        kept = into / name
        try:
            text = source.read_text(encoding="utf-8", errors="replace")
        except FileNotFoundError, NotADirectoryError:
            # Nothing is at that path: no file, or a parent that is no directory.
            absent.append(name)
            _writable(kept.unlink, kept, missing_ok=True)
            note(f"{name} is absent: the instance under {instance.state_dir} never wrote it")
            continue
        except OSError as error:
            unreadable[name] = f"{type(error).__name__}: {error.strerror or error}"
            _writable(kept.unlink, kept, missing_ok=True)
            note(f"{name} is unreadable under {instance.state_dir}: {unreadable[name]}")
            continue
        _writable(kept.parent.mkdir, kept.parent, parents=True, exist_ok=True)
        _writable(kept.write_text, kept, redacted(text), encoding="utf-8")
        retained.append(name)
    answer = Retention(
        instance=named,
        into=str(into.resolve()),
        retained=retained,
        absent=absent,
        unreadable=unreadable,
    )
    record_path = into / RETAINED_RECORD
    _writable(
        record_path.write_text, record_path, json.dumps(answer, indent=2) + "\n", encoding="utf-8"
    )
    return answer


def retained_line(retention: Retention) -> str:
    """The one line `retain` answers with: how many logs it kept, and where the record is."""
    kept = len(retention["retained"])
    every = kept + len(retention["absent"]) + len(retention["unreadable"])
    record = Path(retention["into"]) / RETAINED_RECORD
    return f"kept {kept} of {every} logs under {retention['into']}; the record is {record}"


def _writable(write: Callable[..., object], path: Path, *args: object, **kwargs: object) -> None:
    """Make one write of a retention, reporting a refusal as `retain-unwritable`.

    Raises:
        StartupError: If the filesystem refused the write.
    """
    try:
        write(*args, **kwargs)
    except OSError as error:
        raise StartupError(
            "retain-unwritable", f"could not write {path}: {error.strerror or error}"
        ) from error


def diagnostics(instance: Instance, supervisor_status: str | None) -> dict[str, object]:
    """Bounded, redacted observations after a journey's state deadline expires."""
    redacted = redactor(instance)

    logs: dict[str, object] = {}
    for path in (
        instance.server_log,
        instance.octoprint_log,
        instance.basedir / "logs" / "serial.log",
        instance.basedir / "logs" / "plugin_virtual_printer_serial.log",
    ):
        try:
            with path.open("rb") as stream:
                stream.seek(0, os.SEEK_END)
                offset = max(0, stream.tell() - 65536)
                stream.seek(offset)
                if offset:
                    stream.readline(65536)
                tail = stream.read(65536).decode("utf-8", errors="replace")
            logs[path.name] = [redacted(line)[:500] for line in tail.splitlines()[-40:]]
        except OSError as error:
            logs[path.name] = type(error).__name__

    observations: dict[str, object] = {}
    for endpoint in ("/api/job", "/api/printer", "/api/connection"):
        try:
            record = json.loads(instance.record.read_text(encoding="utf-8"))
            # llmlint: ignore[async_typed_clients_at_boundaries] one blocking diagnostic child
            status, body = call(record_url(record), api_key(instance), endpoint, timeout=5.0)
            observations[endpoint] = {
                "status": status,
                "body": redacted(json.dumps(body))[:4096],
            }
        except (OSError, ValueError, RuntimeError, http.client.HTTPException) as error:
            observations[endpoint] = type(error).__name__
    return {
        "octoprint": observations,
        "printobserver_last_status": redacted(supervisor_status or "no supervisor supplied")[:4096],
        "logs": logs,
    }


def argument_parser() -> argparse.ArgumentParser:
    """The command surface, whose defaults every recipe and caller shares."""
    parser = argparse.ArgumentParser(prog="octoprint-env", description=__doc__)
    parser.add_argument(
        "command",
        choices=("install", "up", "down", "upload", "terminal", "connect", "diagnostics", "retain"),
    )
    parser.add_argument(
        "--line",
        default=None,
        help="the one line `terminal` types at the running instance's terminal",
    )
    parser.add_argument(
        "--supervisor-status",
        help="the last supervisor status read by a timed-out journey, for diagnostics",
    )
    parser.add_argument(
        "--file",
        default=None,
        help="the G-code file `upload` puts on the running instance",
    )
    parser.add_argument(
        "--as",
        dest="as_name",
        default=None,
        help="the name `upload` gives it there (default: the file's own)",
    )
    parser.add_argument(
        "--into",
        default=os.environ.get("OCTOPRINT_ENV_RETAIN_DIR", DEFAULT_RETAIN_DIR),
        help="where `retain` keeps the instance's logs (default: %(default)s)",
    )
    parser.add_argument(
        "--state-dir",
        default=os.environ.get("OCTOPRINT_ENV_STATE_DIR", DEFAULT_STATE_DIR),
        help="the directory this environment lives under (default: %(default)s)",
    )
    parser.add_argument(
        "--mode",
        choices=("virtual", "serial"),
        default=os.environ.get("OCTOPRINT_ENV_MODE", "virtual"),
        help="the virtual printer, or a serial device (default: %(default)s)",
    )
    parser.add_argument(
        "--device",
        default=os.environ.get("OCTOPRINT_ENV_DEVICE", ""),
        help="the serial device to connect to, in `--mode serial`",
    )
    parser.add_argument(
        "--baudrate",
        type=int,
        default=int(os.environ.get("OCTOPRINT_ENV_BAUDRATE", DEFAULT_BAUDRATE)),
        help="the baud rate to connect at (default: %(default)s)",
    )
    parser.add_argument(
        "--port",
        default=os.environ.get("OCTOPRINT_ENV_PORT", "auto"),
        help="the port to listen on, or `auto` for a free one (default: %(default)s)",
    )
    parser.add_argument(
        "--print",
        dest="printing",
        action=argparse.BooleanOptionalAction,
        default=None,
        help=(
            "start the hold print once connected; on by default in `--mode virtual` "
            "and off by default in `--mode serial`, because a real printer moves"
        ),
    )
    parser.add_argument(
        "--start-timeout",
        type=float,
        default=float(os.environ.get("OCTOPRINT_ENV_START_TIMEOUT", "180")),
        help="seconds to wait for each step of starting (default: %(default)s)",
    )
    return parser


def connection_of(arguments: argparse.Namespace) -> Connection:
    """The connection the arguments ask for.

    Raises:
        StartupError: If `--mode serial` names no device.
    """
    if arguments.mode == "virtual":
        return Connection("virtual", VIRTUAL_DEVICE, arguments.baudrate)
    if not arguments.device:
        here = serial_platform()
        # llmlint: ignore[cli_output_contract] suppressions.toml has the reason.
        raise StartupError(
            "serial-device-misnamed",
            f"`--mode serial` names no device: pass `--device {here.example}`, or set "
            f"{here.assignment('OCTOPRINT_ENV_DEVICE', here.example)}",
        )
    return Connection("serial", arguments.device, arguments.baudrate)


def main(argv: list[str] | None = None) -> int:
    """Run one command, reporting every failure by name and next action."""
    arguments = argument_parser().parse_args(argv)
    try:
        connection = connection_of(arguments)
        instance = Instance(Path(arguments.state_dir), connection)
        answer: Mapping[str, object]
        match arguments.command:
            case "install":
                install(instance)
                answer = summarize_install(instance)
            case "down":
                answer = stop(instance)
            case "diagnostics":
                answer = diagnostics(instance, arguments.supervisor_status)
            case "retain":
                # The record is written beside the logs it names; what is
                # printed is only where to find it.
                print(retained_line(retain(instance, Path(arguments.into))))
                return 0
            case "terminal":
                if not arguments.line:
                    raise StartupError(
                        "terminal-refused", "`terminal` needs the line, named with `--line`"
                    )
                answer = at_the_terminal(instance, arguments.line)
            case "connect":
                answer = at_the_terminal(instance, None)
            case "upload":
                if not arguments.file:
                    raise StartupError(
                        "upload-refused", "`upload` needs the file, named with `--file`"
                    )
                answer = upload(instance, Path(arguments.file), arguments.as_name)
            case _:
                printing = (
                    connection.is_virtual if arguments.printing is None else arguments.printing
                )
                port = None if str(arguments.port) == "auto" else int(arguments.port)
                answer = up(instance, port, printing=printing, timeout=arguments.start_timeout)
    except StartupError as failure:
        print(f"octoprint-env: failed: {failure.failure_class}", file=sys.stderr)
        print(f"  what happened: {failure.detail}", file=sys.stderr)
        print(f"  next action: {failure.next_action}", file=sys.stderr)
        return 1
    except Exception as error:
        print(
            "octoprint-env: failed outside the declared failure classes "
            f"({', '.join(FAILURE_CLASSES)}), with the underlying error's own text:",
            file=sys.stderr,
        )
        print(f"  {type(error).__name__}: {error}", file=sys.stderr)
        return 1
    print(json.dumps(answer, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
