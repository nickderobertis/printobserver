#!/bin/sh
# Put the printobserver service in place, and start nothing.
#
# The second of the three commands of the end-user install path AGENTS.md's "The
# end-user install path" section states; `just check-repo` refuses a tree in
# which this path, or the unit name below, differs from what that section says.
#
# It places FOUR things and no more: the program, the configuration, the state
# directory, and the service definition — a systemd unit on Linux, a launchd
# property list on macOS. It does NOT enable, load or start the service, and it
# must never be changed to — nor given an option that does. This service
# commands a 3D printer, so installing a package must not, as a side effect,
# start a process that can move a machine. Starting is the operator's own
# second command, which this script prints when it is done.
#
# Usage:
#   install-service.sh [--root DIR] [--binary PATH] [--user NAME]
#                      [--observation-interval-seconds N]
#
#   --root    install beneath DIR rather than beneath /. This is how a test owns
#             a throwaway root; the paths under it are the real ones.
#   --binary  the printobserver program to install. Defaults to the one on PATH,
#             which is what any of the install path's three routes puts there.
#   --user    the user the service runs as. Defaults to a system user named
#             `printobserver` when this runs as root, and to the invoking user
#             otherwise — because a caller who cannot create a user cannot hand
#             the state directory to one either.
#   --observation-interval-seconds
#             how often every active print is observed, written into the
#             configuration as supervisor.observation_interval_s: a whole number
#             of seconds above zero, refused otherwise exactly as the server
#             would refuse it. Left out, the configuration takes the server's own
#             default. A configuration already in place is left alone, this
#             value with it.
#
# Which service manager is written for is read off `uname -s`: Linux is systemd
# and Darwin is launchd, as AGENTS.md's supported-platform list states.
set -eu

UNIT_NAME="printobserver.service"
LAUNCHD_LABEL="io.github.nickderobertis.printobserver"
PROGRAM="printobserver"
SERVICE_USER=""
BINARY=""
ROOT=""
INTERVAL=""
INTERVAL_LINE="# observation_interval_s = 120"
UNWRITTEN=""

die() {
    echo "install-service.sh: $1" >&2
    exit 1
}

# Every value this script is given is written into the TOML configuration, and
# on Linux into a systemd unit. Those formats do not give this installer a safe
# spelling for a quote, a backslash or a newline, so refuse one before writing a
# document that the program or service manager would read as something else.
plain() {
    [ -n "$2" ] || die "$1 is empty"
    case "$2" in
        *[\"\\]*)
            die "$1 carries a quote or a backslash, which a unit file and a TOML \
document have no escape for. Pass a path without quotes or backslashes."
            ;;
    esac
    case "$2" in
        *"
"*)
            die "$1 carries a newline, which a unit file reads as the end of a setting. \
Pass a path without newlines."
            ;;
    esac
}

# The server's `supervisor.observation_interval_s`, which it reads as a whole
# number of seconds and refuses at zero, and which a TOML document holds as an
# integer: digits alone, with no sign, no leading zero, and no more than a 64-bit
# signed integer holds — the last checked digit by digit, as `sort` orders two
# numbers of one length. A value outside that is refused before anything is
# placed, rather than written into a configuration the service would then refuse
# to start under.
LARGEST_INTEGER="9223372036854775807"
interval() {
    refused="--observation-interval-seconds takes a whole number of seconds above \
zero, written in digits alone, and '$1' is not one: an interval of zero observes a \
print again the moment its last turn returns. Pass a positive number of seconds, or \
leave --observation-interval-seconds out for the server's default."
    case "$1" in
        "" | 0* | *[!0123456789]*) die "$refused" ;;
    esac
    [ "${#1}" -le "${#LARGEST_INTEGER}" ] || die "$refused"
    if [ "${#1}" -eq "${#LARGEST_INTEGER}" ]; then
        printf '%s\n%s\n' "$1" "$LARGEST_INTEGER" | LC_ALL=C sort -c 2>/dev/null ||
            die "$refused"
    fi
}

# A system user name, as `useradd` and a unit's `User=` take one: a letter or an
# underscore, then letters, digits, underscores and hyphens. The letters are
# spelled out rather than written as a range: macOS's own `sh` matches `[a-z]` by
# the locale's collation, in which capitals fall between the lower-case letters.
LOWER="abcdefghijklmnopqrstuvwxyz"
user_name() {
    case "$1" in
        ["$LOWER"_]*) ;;
        *) die "$1 is not a system user name: it does not begin with a letter or an \
underscore" ;;
    esac
    case "$1" in
        *[!"$LOWER"0123456789_-]*)
            die "$1 is not a system user name: it carries something other than \
letters, digits, underscores and hyphens"
            ;;
    esac
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --root)
            [ "$#" -ge 2 ] || die "--root takes a directory"
            plain "--root" "$2"
            ROOT="$2"
            shift 2
            ;;
        --binary)
            [ "$#" -ge 2 ] || die "--binary takes the path of the $PROGRAM program"
            plain "--binary" "$2"
            BINARY="$2"
            shift 2
            ;;
        --user)
            [ "$#" -ge 2 ] || die "--user takes a user name"
            user_name "$2"
            SERVICE_USER="$2"
            shift 2
            ;;
        --observation-interval-seconds)
            [ "$#" -ge 2 ] || die "--observation-interval-seconds takes a number of seconds"
            interval "$2"
            INTERVAL="$2"
            INTERVAL_LINE="observation_interval_s = $2"
            shift 2
            ;;
        --help | -h)
            sed -n '2,37p' "$0"
            exit 0
            ;;
        *)
            die "$1 is not an option of this script"
            ;;
    esac
done

SYSTEM="$(uname -s)" || die "\`uname -s\` failed, so this host's service manager could not be selected. Fix uname, then run the installer again."
case "$SYSTEM" in
    Linux) MANAGER="systemd" ;;
    Darwin) MANAGER="launchd" ;;
    *)
        die "this is $SYSTEM, for which this script writes no service definition. Run it \
on Linux or macOS, or run \`printobserver server --config <file>\` under this system's own \
service manager yourself."
        ;;
esac

if [ -z "$BINARY" ]; then
    BINARY="$(command -v "$PROGRAM" || true)"
fi
[ -n "$BINARY" ] || die "no $PROGRAM program on PATH. Take one of the three routes \
AGENTS.md's install path states, or pass --binary."
plain "the $PROGRAM program on PATH" "$BINARY"
[ -x "$BINARY" ] || die "$BINARY is not executable. Run \`chmod +x $BINARY\`, or pass \
--binary the program one of the install path's three routes put on your path."

# A property list is XML, which reads an ampersand or an angle bracket as markup
# rather than as part of a value. Validate after resolving the default binary,
# so a program found on PATH crosses the same boundary as an explicit one.
if [ "$MANAGER" = "launchd" ]; then
    for given in "$ROOT" "$BINARY"; do
        case "$given" in
            *[\&\<\>]*)
                die "$given carries an ampersand or an angle bracket, which a property \
list reads as markup. Pass --root and --binary paths without them."
                ;;
        esac
    done
fi

if [ -z "$SERVICE_USER" ]; then
    if [ "$(id -u)" -eq 0 ]; then
        SERVICE_USER="$PROGRAM"
    else
        SERVICE_USER="$(id -un)"
    fi
    user_name "$SERVICE_USER"
fi

# The four places, spelled once. Everything below writes into one of them. The
# first three are the same on every platform, so the sign-in command AGENTS.md
# states is one command; the service definition's is its manager's own.
BIN_DIR="$ROOT/usr/local/lib/$PROGRAM"
CONF_DIR="$ROOT/etc/$PROGRAM"
STATE_DIR="$ROOT/var/lib/$PROGRAM"
if [ "$MANAGER" = "launchd" ]; then
    # The directory launchd loads system-wide daemons from at boot.
    DEFINITION_DIR="$ROOT/Library/LaunchDaemons"
    INSTALLED_DEFINITION="$DEFINITION_DIR/$LAUNCHD_LABEL.plist"
    START_COMMAND="sudo launchctl bootstrap system /Library/LaunchDaemons/$LAUNCHD_LABEL.plist"
else
    DEFINITION_DIR="$ROOT/etc/systemd/system"
    INSTALLED_DEFINITION="$DEFINITION_DIR/$UNIT_NAME"
    START_COMMAND="sudo systemctl enable --now $UNIT_NAME"
fi

INSTALLED_BINARY="$BIN_DIR/$PROGRAM"
INSTALLED_CONFIG="$CONF_DIR/config.toml"

# The paths the unit and the configuration name are the ones the SERVICE will
# see, which are the ones without the throwaway root in front of them. A unit
# written under `--root` that named the root would stop working the moment it
# was copied to the machine it describes.
RUNTIME_BINARY="/usr/local/lib/$PROGRAM/$PROGRAM"
RUNTIME_CONFIG="/etc/$PROGRAM/config.toml"
RUNTIME_STATE="/var/lib/$PROGRAM"
if [ -n "$ROOT" ]; then
    RUNTIME_BINARY="$INSTALLED_BINARY"
    RUNTIME_CONFIG="$INSTALLED_CONFIG"
    RUNTIME_STATE="$STATE_DIR"
fi

# The service user's home is inside the state directory, and so is every file
# the supervising agent's harness keeps. The unit hides every home under /home,
# /root and /run/user and lets the service write to the state directory alone,
# so a harness pointed at a home anywhere else could neither sign in nor run.
HOME_DIR="$STATE_DIR/home"
RUNTIME_HOME="$RUNTIME_STATE/home"

# A macOS system user, as `dscl` records one: an id below 500, where macOS keeps
# the users services run as, shared by a group of the same name, hidden from the
# login window and given no shell.
create_launchd_user() {
    # The group is created beside the user and shares its name, so a group of
    # that name with no user is somebody else's: it is neither written over
    # here nor, should a later write fail, removed by the rollback below.
    if dscl . -read "/Groups/$1" >/dev/null 2>&1; then
        die "there is a group $1 but no user $1, so the system user cannot be created beside it. Remove that group, or pass --user a user that already exists."
    fi
    users="$(dscl . -list /Users UniqueID)" ||
        die "\`dscl . -list /Users UniqueID\` failed while finding a free system-user id. Fix the reported directory-service error, or pass --user a user that already exists."
    groups="$(dscl . -list /Groups PrimaryGroupID)" ||
        die "\`dscl . -list /Groups PrimaryGroupID\` failed while finding a free system-user id. Fix the reported directory-service error, or pass --user a user that already exists."
    # An id may be negative: macOS keeps `nobody` at -2, `nogroup` at -1 and
    # `_unknown` at -99, and a listing that carries them is a healthy one.
    taken="$(printf '%s\n%s\n' "$users" "$groups" | awk '
        NF == 0 { next }
        NF != 2 || $2 !~ /^-?[0-9]+$/ { exit 1 }
        { print $2 }
    ')" || die "directory service returned a malformed user or group id while finding a free system-user id. Run the two reported \`dscl -list\` commands and repair the record they print, or pass --user a user that already exists."
    number=400
    while printf '%s\n' "$taken" | grep -qx "$number"; do
        number=$((number + 1))
        [ "$number" -lt 500 ] ||
            die "every macOS system-user id from 400 to 499 is already taken, so there is no free one for $1. Remove a user or group that no longer needs its id, or pass --user a user that already exists."
    done
    creating="$1"
    dscl_create "/Groups/$1" PrimaryGroupID "$number"
    dscl_create "/Groups/$1" Password '*'
    dscl_create "/Users/$1" UniqueID "$number"
    dscl_create "/Users/$1" PrimaryGroupID "$number"
    dscl_create "/Users/$1" UserShell /usr/bin/false
    dscl_create "/Users/$1" NFSHomeDirectory "$RUNTIME_HOME"
    dscl_create "/Users/$1" RealName "$PROGRAM service"
    dscl_create "/Users/$1" IsHidden 1
    dscl_create "/Users/$1" Password '*'
}

# One write of the user being created. A write that fails leaves the records
# written before it standing, and a half-made user is one the next run finds
# with `id` and takes for a whole one — so both records, which this run alone
# created, are removed before the failure is reported.
dscl_create() {
    record="$1"
    attribute="$2"
    value="$3"
    if ! dscl . -create "$record" "$attribute" "$value"; then
        left=""
        for partial in "/Users/$creating" "/Groups/$creating"; do
            # A record the failed write never reached is not there to remove.
            dscl . -read "$partial" >/dev/null 2>&1 || continue
            dscl . -delete "$partial" >/dev/null 2>&1 || left="$left $partial"
        done
        if [ -n "$left" ]; then
            die "\`dscl . -create $record $attribute\` failed while creating the system user, and the partial record(s)$left could not be removed. Remove them with \`dscl . -delete\`, fix the reported directory-service error, or pass --user a user that already exists."
        fi
        die "\`dscl . -create $record $attribute\` failed while creating the system user; the partial records for $creating were removed. Fix the reported directory-service error, or pass --user a user that already exists."
    fi
}

if ! id -u "$SERVICE_USER" >/dev/null 2>&1; then
    [ "$(id -u)" -eq 0 ] ||
        die "there is no user $SERVICE_USER and this is not root, so it cannot be created. Run this as root, or pass --user a user that already exists."
    if [ "$MANAGER" = "launchd" ]; then
        create_launchd_user "$SERVICE_USER" ||
            die "the system user $SERVICE_USER could not be created. Create it yourself \
with \`dscl\`, or pass --user a user that already exists."
    else
        useradd --system --no-create-home --home-dir "$RUNTIME_HOME" \
            --shell /usr/sbin/nologin "$SERVICE_USER" ||
            die "the system user $SERVICE_USER could not be created. Create it yourself \
(\`useradd --system $SERVICE_USER\`), or pass --user a user that already exists."
    fi
fi

# What every failed write here says, so that the two heredocs below can name it
# without a line continuation inside a quoted string, which reads as a syntax
# error to a shell linter.
WRITE_REFUSED="a file could not be written under $ROOT/. Run this as root, or pass \
--root a directory you can write to."

mkdir -p "$BIN_DIR" "$CONF_DIR" "$DEFINITION_DIR" ||
    die "$ROOT/ could not be made writable for the install. Run this as root, or pass \
--root a directory you own."

install -m 0755 "$BINARY" "$INSTALLED_BINARY" ||
    die "$BINARY could not be copied to $INSTALLED_BINARY. Run this as root, or pass \
--root a directory you can write to."

# 0700 and owned by the service's own user: this directory holds the whole
# record of what a printer did and what an agent decided, including the
# snapshots. Nothing else on the machine has any business reading it.
mkdir -p "$STATE_DIR" ||
    die "$STATE_DIR could not be created. Run this as root, or pass --root a directory \
you can write to."
chown "$SERVICE_USER" "$STATE_DIR" ||
    die "$STATE_DIR could not be handed to $SERVICE_USER. Run this as root, or pass \
--user the user running this script."
chmod 0700 "$STATE_DIR" ||
    die "$STATE_DIR could not be made private. Run this as root, or pass --root a \
directory you own."
mkdir -p "$HOME_DIR" ||
    die "$HOME_DIR could not be created. Run this as root, or pass --root a directory \
you own."
chown "$SERVICE_USER" "$HOME_DIR" ||
    die "$HOME_DIR could not be handed to $SERVICE_USER. Run this as root."
chmod 0700 "$HOME_DIR" ||
    die "$HOME_DIR could not be made private. Run this as root."

# An existing configuration is left exactly as it is: a reinstall must not
# overwrite the operator's own values with a template's.
if [ -e "$INSTALLED_CONFIG" ]; then
    # llmlint: ignore[tool_output_is_signal] suppressions.toml has the reason.
    echo "install-service.sh: $INSTALLED_CONFIG is already there and was left alone" >&2
    if [ -n "$INTERVAL" ]; then
        UNWRITTEN=" (--observation-interval-seconds was not written into it, because \
it was already there; set supervisor.observation_interval_s there yourself)"
    fi
else
    cat >"$INSTALLED_CONFIG" <<CONFIG || die "$WRITE_REFUSED"
# printobserver's one configuration file.
#
# Every value below is validated when the service starts, and a value that
# cannot work is refused naming this file's own field for it. Fill in the three
# marked FILL IN before enabling the service.

state_dir = "$RUNTIME_STATE"
listen = "127.0.0.1:8420"

[octoprint]
# FILL IN: where your OctoPrint answers, and the API key it authenticates by.
url = "http://127.0.0.1:5000"
api_key = ""
# "commandable" if the machine has a part-cooling fan this service may command,
# "absent" if it has none.
fan = "commandable"

[supervisor]
# The harness identity supervision turns run on.
harness = "claude-code"
# The agent's skill, which this program does not carry. Install it here, as
# root, before starting the service:
#   gh skill install nickderobertis/printobserver printobserver --dir $RUNTIME_STATE/skills
skill_path = "$RUNTIME_STATE/skills/printobserver/SKILL.md"
# How often every active print is looked in on, and its agent given a turn,
# whether or not the detector has alerted. Left out, every 120 seconds: an
# eight-hour print is 240 turns. Raise it to spend less; zero is refused.
$INTERVAL_LINE
# The conversation size, in tokens, at or above which a print's session is
# compacted while no turn of it runs, so each check stays near a fixed cost.
# A new event cancels a compaction rather than waiting on it.
idle_compact_tokens = 150000
# The size at which the harness compacts a session on its own during a turn:
# the backstop for one turn growing past the idle compaction.
auto_compact_tokens = 200000

[ingress]
# FILL IN: the shared secret Obico's webhook notification plugin must carry.
# Anything that can post to the ingress can pause a printer.
shared_secret = ""
# The answer bound is left out on purpose. The default this program ships is
# already below the timeout Obico posts under, and writing that number here
# would be a second copy of it to keep right; see AGENTS.md, "The Obico ingress
# answer bound".

# The operator's credential is never written in this file: the service keeps
# only its verifier, so nothing a supervision turn can read authenticates as the
# operator. As yourself, unprivileged, run
#   printobserver credential issue
# which writes the credential into your own client configuration, readable by
# you alone, and prints one line to put here, above the first [table] header:
#   api.credential_verifier = "sha256:..."
# then restart the service. Until that line is here the service supervises and
# refuses every operator request. Each supervision turn is handed a credential
# of its own in its environment, so nothing else is needed for the agent.

# Optional: a fresh look at the print. A URL answering one still image, such as
# go2rtc's frame.jpeg for the printer's camera. Left out, a supervising agent's
# looks carry the printer's state but no frame.
# [camera]
# snapshot_url = "http://127.0.0.1:1984/api/frame.jpeg?src=camera"
# Optional, with a camera: the path of this camera's calibration file, which
# tools/camera-calibration fits once per printer and again whenever the camera
# moves. With it, a check can draw the planned toolpath where it sits in the
# camera's view. The service refuses to start with an unreadable or invalid
# file. Left out, nothing is drawn.
# calibration = "/path/to/core-one-2026-09-27.json"

# Optional: Obico's own API and its failure detector. With the address and the
# token, Obico's record of the printer is read once per observation interval,
# which is how the detector's status says Obico is scoring a print, and a print
# Obico paused, and the agent adjusted and the supervisor resumed, is
# acknowledged to Obico, which re-arms its detection for the rest of the print.
# Give both keys or neither; the token is an OAuth2 access token from the Obico
# instance's own administration. With one printer in Obico, that printer is
# found and read with nothing more; printer_id = <the number in its Obico page's
# address> is needed only when Obico has several printers, to name the one read.
# ml_api_url is Obico's detector service, whose health check is asked during
# every print; left out, nothing asks it.
# [obico]
# url = "http://127.0.0.1:3334"
# access_token = ""
# ml_api_url = "http://127.0.0.1:3333"

# How a start checks the spools loaded against what its file needs, by
# OctoPrint's own analysis of it. Every key is optional; left out, a start is
# refused while the spool on a tool holds less than the print needs plus 10%
# (and at least 5 g), while its figure is unverified, or while OctoPrint has
# no analysis of the file after waiting 300 seconds for one. "warn" lets such
# a start go ahead and records that it warned; "off" checks nothing. An
# operator may start one anyway with "--override-filament-check true". The
# same mode governs the material check, which refuses a start whose file was
# sliced for another material than the spool on tool 0, or names none; an
# operator may start one anyway with "--override-material-check true".
# [spools]
# preflight = "refuse"
# buffer_percent = 10.0
# buffer_min_g = 5.0
# analysis_wait_seconds = 300

# Which build sheets a print of each material may go down on, keyed by the
# material of the spool on tool 0. Every start names its sheet in its
# manifest's "sheet", and one naming none is refused whatever is overridden.
# Left out, the defaults commented below apply; written, this table replaces
# them whole. A start whose sheet the table does not allow its material on, or
# whose material it has no entry for, is refused under the same mode; an
# operator may start one anyway with "--override-sheet-check true".
# [sheets.allowed]
# PLA = ["smooth-pei"]
# PETG = ["textured-pei"]

# What any actor may ask for at all. A manifest may narrow these; nothing may
# widen them. The system resumes a print the detector paused once the agent's
# adjustment to it is in, and puts back a bounded adjustment when it expires.
[safety]
agent_min_interval_s = 30

[safety.allowed]
feedrate = { min = 0.5, max = 1.5 }
flowrate = { min = 0.9, max = 1.1 }
fan = { min = 0.0, max = 100.0 }
# The chamber's fans, held at a speed by set_chamber_fan.
chamber_fan = { min = 0.0, max = 100.0 }
bed_target = { min = 0.0, max = 110.0 }
"tool_target:0" = { min = 0.0, max = 260.0 }

# Who may ask for what. The spool commands (registering, loading,
# unloading, correcting and retiring a spool) and closing a print record left
# open are the operator's, and the agent is granted none of them: a
# configuration granting the agent close_print is refused at start.
# restore_chamber sends the chamber's standing target and fan mode again, and
# set_chamber_fan holds the chamber's fans at a speed; a configuration granting
# neither refuses both. The agent's own nozzle targets and speeds are held to
# [safety.agent_correction] as well: never above the file's own nozzle target
# where the print is, nor more than nozzle_below_file_c (10) below it, and no
# speed below feedrate_min (0.6). Left out, those defaults apply.
[safety.actions]
operator = ["pause", "resume", "cancel", "start_print", "set_feedrate_factor",
            "set_flowrate_factor", "set_tool_target_c", "set_bed_target_c",
            "set_fan_percent", "restore_chamber", "set_chamber_fan",
            "acknowledge_failure", "close_print", "register_spool", "load_spool",
            "unload_spool", "adjust_spool", "retire_spool"]
agent = ["pause", "set_feedrate_factor", "set_flowrate_factor",
         "set_tool_target_c", "set_fan_percent", "restore_chamber", "set_chamber_fan",
         "acknowledge_failure"]
system = ["resume", "set_feedrate_factor", "set_flowrate_factor",
          "set_tool_target_c", "set_bed_target_c", "set_fan_percent",
          "set_chamber_fan"]
CONFIG
    chown "$SERVICE_USER" "$INSTALLED_CONFIG" ||
        die "$INSTALLED_CONFIG could not be handed to $SERVICE_USER. Run this as root."
    chmod 0600 "$INSTALLED_CONFIG" ||
        die "$INSTALLED_CONFIG could not be made private. Run this as root."
fi

if [ "$MANAGER" = "launchd" ]; then
    # RunAtLoad starts it when launchd loads it, which for a property list in
    # /Library/LaunchDaemons is at every boot; KeepAlive with SuccessfulExit false
    # starts it again whenever it ends other than successfully, which a process
    # killed by a signal has not. The PATH is where a harness program installed
    # as root is found on either processor.
    cat >"$INSTALLED_DEFINITION" <<PLIST || die "$WRITE_REFUSED"
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$LAUNCHD_LABEL</string>
    <key>ProgramArguments</key>
    <array>
        <string>$RUNTIME_BINARY</string>
        <string>server</string>
        <string>--config</string>
        <string>$RUNTIME_CONFIG</string>
    </array>
    <key>UserName</key>
    <string>$SERVICE_USER</string>
    <key>WorkingDirectory</key>
    <string>$RUNTIME_STATE</string>
    <key>EnvironmentVariables</key>
    <dict>
        <key>HOME</key>
        <string>$RUNTIME_HOME</string>
        <key>PATH</key>
        <string>/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin</string>
    </dict>
    <key>StandardErrorPath</key>
    <string>$RUNTIME_STATE/$PROGRAM.log</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>5</integer>
</dict>
</plist>
PLIST
else
    cat >"$INSTALLED_DEFINITION" <<UNIT || die "$WRITE_REFUSED"
[Unit]
Description=printobserver, a supervision layer between a 3D printer and an agent
Documentation=https://github.com/nickderobertis/printobserver
After=network-online.target
Wants=network-online.target

[Service]
Type=exec
User=$SERVICE_USER
Environment=HOME=$RUNTIME_HOME
ExecStart=$RUNTIME_BINARY server --config $RUNTIME_CONFIG
WorkingDirectory=$RUNTIME_STATE
Restart=on-failure
RestartSec=5
NoNewPrivileges=true
PrivateTmp=true
ProtectHome=true
ProtectSystem=strict
ReadWritePaths=$RUNTIME_STATE

[Install]
WantedBy=multi-user.target
UNIT
fi
chmod 0644 "$INSTALLED_DEFINITION" ||
    die "$INSTALLED_DEFINITION could not be made readable. Run this as root."

echo "install-service.sh: installed $INSTALLED_BINARY, $INSTALLED_CONFIG, $STATE_DIR \
and $INSTALLED_DEFINITION and started nothing; install the agent's skill with \
gh skill install nickderobertis/printobserver printobserver --dir $RUNTIME_STATE/skills, \
run printobserver credential issue as yourself and put the api.credential_verifier \
line it prints into $INSTALLED_CONFIG$UNWRITTEN, edit the rest of $INSTALLED_CONFIG, \
then run: $START_COMMAND" >&2
