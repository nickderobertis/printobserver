# Put the printobserver Windows service in place, and start nothing.
#
# The Windows form of the installer the end-user install path AGENTS.md's "The
# end-user install path" section states as the first of the `windows-service`
# pair; `just check-repo` refuses a tree in which this path, or the service's
# name below, differs from what that section says.
#
# It places FOUR things and no more: the program, the configuration, the state
# directory, and the service registration with the service control manager. It
# does NOT start the service and does NOT set it to start automatically, and it
# must never be changed to - nor given an option that does. This service
# commands a 3D printer, so installing a package must not, as a side effect,
# start a process that can move a machine - at install or at the next reboot.
# The registration is written to start on demand; setting it to start
# automatically and starting it is the operator's own second command, which this
# script prints when it is done.
#
# Usage, in an elevated PowerShell:
#   install-service.ps1 [-Root DIR] [-Binary PATH] [-ObservationIntervalSeconds N]
#
#   -Root     install beneath DIR rather than beneath the system drive. This is
#             how a test owns a throwaway root; the paths under it are the real
#             ones, and the service is registered naming them.
#   -Binary   the printobserver program to install. Defaults to the one on PATH,
#             which is what any of the install path's three routes puts there.
#   -ObservationIntervalSeconds
#             how often every active print is observed, written into the
#             configuration as supervisor.observation_interval_s: a whole number
#             of seconds above zero, refused otherwise exactly as the server
#             would refuse it. Left out, the configuration takes the server's own
#             default. A configuration already in place is left alone, this
#             value with it.
#
# The service runs as its own virtual account, `NT SERVICE\printobserver`, which
# Windows creates with the registration: no password, no profile, and no right
# to anything this script does not grant it.
param(
    [string]$Root = '',
    [string]$Binary = '',
    [string]$ObservationIntervalSeconds = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# One way of handing arguments to a program, whichever PowerShell runs this.
# Windows PowerShell passes an argument's embedded quotes through unescaped,
# and a newer PowerShell escapes them for most programs; under `Legacy` both do
# the former, so the one command line below that carries embedded quotes is
# escaped by hand here and read the same way everywhere.
if (Test-Path variable:PSNativeCommandArgumentPassing) {
    $PSNativeCommandArgumentPassing = 'Legacy'
}

$ServiceName = 'printobserver'
$Program = 'printobserver.exe'

# The three places the Windows locations declare, spelled once; everything
# below writes into one of them. `crates/printobserver/src/locations.rs` holds
# the program's own copy of these three to what is written here.
$ProgramDirectory = 'C:\Program Files\printobserver'
$ConfigPath = 'C:\ProgramData\printobserver\config.toml'
$StateDirectory = 'C:\ProgramData\printobserver\state'

function Fail([string]$Message) {
    [Console]::Error.WriteLine("install-service.ps1: $Message")
    exit 1
}

# What a refusal of the host's own says, as one clause of a sentence here.
function Why($Error) {
    return "$Error".Trim().TrimEnd('.')
}

# What a reinstall found and kept, said once, in the one line printed at the
# end: a reader of that line learns what survived without a second line to
# find it in.
$Kept = @()

# Every value this script is given is written into a TOML document, in which a
# literal string has no escape for a single quote, and into the service's own
# command line, in which a double quote ends a path. So a value carrying either,
# or a newline, is refused here rather than registering a service that starts
# something else.
function Plain([string]$Name, [string]$Value) {
    if ($Value.Contains('"') -or $Value.Contains("'")) {
        Fail "$Name carries a quote, which a service's command line and a TOML document have no escape for. Pass $Name a path with no quote in it - move or rename the directory if its name has one."
    }
    if ($Value.Contains("`n") -or $Value.Contains("`r")) {
        Fail "$Name carries a newline, which a TOML document reads as the end of a setting. Pass $Name a path on one line."
    }
}

# One of the three places, beneath the throwaway root when one was given: the
# same path with the drive taken off the front. The separator is this host's
# own, so a root on a host that is not Windows holds real directories rather
# than names with backslashes in them.
function Under-Root([string]$Path) {
    # llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
    if ([string]::IsNullOrEmpty($Root)) {
        return $Path
    }
    $relative = ($Path -replace '^[A-Za-z]:\\', '') -replace '\\', [IO.Path]::DirectorySeparatorChar
    return Join-Path $Root $relative
}

# Run one program, and refuse to go on when it fails, naming what it said and
# what to do next.
#
# Its own error preference, because Windows PowerShell turns a program's
# standard error, read here so that it can be quoted back, into a terminating
# error under `Stop` - before the exit status that says whether it failed.
function Must([string]$What, [string]$Next, [scriptblock]$Command) {
    $ErrorActionPreference = 'Continue'
    $said = & $Command 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) {
        Fail "$What failed: $($said.Trim()). $Next"
    }
}

# The one next action every refusal of the service control manager or the
# access-control tool shares: both need an elevated PowerShell, and the manager
# says what it holds when asked.
$Elevate = "Run this from an elevated PowerShell; ``sc.exe query $ServiceName`` says what the service control manager holds."

if ($Root) { Plain '-Root' $Root }
if ($Binary) { Plain '-Binary' $Binary }

# The interval is the server's `supervisor.observation_interval_s`, which it
# reads as a whole number of seconds and refuses at zero, and which a TOML
# document holds as an integer: digits alone, with no sign, no leading zero, and
# no more than a 64-bit signed integer holds. A value outside that is refused
# here, before anything is placed, rather than written into a configuration the
# service would then refuse to start under.
$Interval = '# observation_interval_s = 120'
if ($PSBoundParameters.ContainsKey('ObservationIntervalSeconds')) {
    $seconds = [long]0
    if (-not ($ObservationIntervalSeconds -cmatch '^[1-9][0-9]*$' -and
            [long]::TryParse($ObservationIntervalSeconds, [ref]$seconds))) {
        Fail "-ObservationIntervalSeconds takes a whole number of seconds above zero, written in digits alone, and '$ObservationIntervalSeconds' is not one: an interval of zero observes a print again the moment its last turn returns. Pass a positive number of seconds, or leave -ObservationIntervalSeconds out for the server's default."
    }
    $Interval = "observation_interval_s = $seconds"
}

if (-not $Binary) {
    $found = Get-Command $ServiceName -CommandType Application -ErrorAction SilentlyContinue
    if ($found) { $Binary = $found.Source }
}
if (-not $Binary) {
    Fail "no $ServiceName program on PATH. Take one of the three routes AGENTS.md's install path states, or pass -Binary."
}
if (-not (Test-Path -LiteralPath $Binary -PathType Leaf)) {
    Fail "$Binary is not a file. Pass -Binary the program one of the install path's three routes put on your path."
}
Plain '-Binary' $Binary

$InstalledBinary = Join-Path (Under-Root $ProgramDirectory) $Program
$InstalledConfig = Under-Root $ConfigPath
$InstalledState = Under-Root $StateDirectory
# Where the agent's skill is installed, and the SKILL.md the configuration names
# in it: the program carries no skill of its own. Joined one component at a time
# so every separator is the host's own.
$InstalledSkills = Join-Path $InstalledState 'skills'
$InstalledSkill = Join-Path (Join-Path $InstalledSkills 'printobserver') 'SKILL.md'

foreach ($directory in @((Split-Path $InstalledBinary), (Split-Path $InstalledConfig), $InstalledState)) {
    try {
        New-Item -ItemType Directory -Path $directory -Force | Out-Null
    } catch {
        Fail "$directory could not be created: $(Why $_). Run this from an elevated PowerShell, or pass -Root a directory you can write to."
    }
    if (-not (Test-Path -LiteralPath $directory -PathType Container)) {
        Fail "$directory could not be created: something that is not a directory is in its way. Pass -Root a directory of its own, or move what is there."
    }
}

try {
    Copy-Item -LiteralPath $Binary -Destination $InstalledBinary -Force
} catch {
    Fail "$Binary could not be copied to ${InstalledBinary}: $(Why $_). Run this from an elevated PowerShell, or pass -Root a directory you can write to."
}

# The registration: this program, started by the service control manager with
# the installed configuration, on demand and as its own virtual account. A
# reinstall over an existing registration updates what it runs and leaves its
# start type as the operator set it, exactly as a rewritten unit leaves a
# systemd enablement alone.
$binPath = "\`"$InstalledBinary\`" server --config \`"$InstalledConfig\`""
$account = "NT SERVICE\$ServiceName"
# Whether the manager already holds this service: it answers a query about one
# it has with success, about one it does not have with 1060, and anything else
# - access denied, a manager that is not running - is a refusal to go on over
# rather than evidence of either.
$ServiceDoesNotExist = 1060
$asked = sc.exe query $ServiceName 2>&1 | Out-String
if ($LASTEXITCODE -eq 0) {
    $Kept += "the registration of $ServiceName was updated and its start type left as set"
    Must "updating the service registration" $Elevate { sc.exe config $ServiceName binPath= $binPath obj= $account }
} elseif ($LASTEXITCODE -eq $ServiceDoesNotExist) {
    Must "registering the service" $Elevate {
        sc.exe create $ServiceName binPath= $binPath start= demand obj= $account DisplayName= $ServiceName
    }
} else {
    Fail "asking the service control manager about $ServiceName failed: $($asked.Trim()). $Elevate"
}
Must "describing the service" $Elevate {
    sc.exe description $ServiceName "printobserver, a supervision layer between a 3D printer and an agent"
}
# What the manager does when the process ends without having reported that it
# stopped: bring it back, five seconds later, however often that happens; a
# day without a failure starts the count again. This is the whole of what
# makes it a service rather than a program somebody has to restart.
Must "setting the service's failure actions" $Elevate {
    sc.exe failure $ServiceName reset= 86400 actions= restart/5000/restart/5000/restart/5000
}

# The state directory and the configuration are the service's own and readable
# by nothing else on the machine but the administrators who installed it: the
# directory holds the whole record of what a printer did and what an agent
# decided, and the configuration holds the printer's key and the ingress secret.
# Inheritance is cut so that nothing granted further up reaches in. The program
# directory is left readable as its parent is, and the service account is
# granted what it needs to run the program from it.
Must "making the state directory private" $Elevate {
    icacls $InstalledState /inheritance:r /grant:r "${account}:(OI)(CI)F" "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F"
}
Must "letting the service run its program" $Elevate {
    icacls (Split-Path $InstalledBinary) /grant "${account}:(OI)(CI)RX"
}

# An existing configuration is left exactly as it is: a reinstall must not
# overwrite the operator's own values with a template's.
if (Test-Path -LiteralPath $InstalledConfig -PathType Leaf) {
    $Kept += "$InstalledConfig was already there and was left alone"
    if ($PSBoundParameters.ContainsKey('ObservationIntervalSeconds')) {
        $Kept += "so -ObservationIntervalSeconds was not written into it; set supervisor.observation_interval_s there yourself"
    }
} else {
    $configuration = @"
# printobserver's one configuration file.
#
# Every value below is validated when the service starts, and a value that
# cannot work is refused naming this file's own field for it. Fill in the three
# marked FILL IN before starting the service.

state_dir = '$InstalledState'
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
# The agent's skill, which this program does not carry. Install it here, from
# an elevated PowerShell, before starting the service:
#   gh skill install nickderobertis/printobserver printobserver --dir $InstalledSkills
skill_path = '$InstalledSkill'
# How often every active print is looked in on, and its agent given a turn,
# whether or not the detector has alerted. Left out, every 120 seconds: an
# eight-hour print is 240 turns. Raise it to spend less; zero is refused.
$Interval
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
# operator. As yourself, in a PowerShell that is not elevated, run
#   & 'C:\Program Files\printobserver\printobserver.exe' credential issue
# which writes the credential into your own client configuration under
# %APPDATA%, and prints one line to put here, above the first [table] header:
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
"@
    try {
        [IO.File]::WriteAllText($InstalledConfig, $configuration.Replace("`r`n", "`n"))
    # llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
    } catch {
        Fail "$InstalledConfig could not be written: $(Why $_). Run this from an elevated PowerShell, or pass -Root a directory you can write to."
    }
    Must "making the configuration private" $Elevate {
        icacls $InstalledConfig /inheritance:r /grant:r "${account}:R" "*S-1-5-32-544:F" "*S-1-5-18:F"
    }
}

$kept = if ($Kept.Count -gt 0) { " (" + ($Kept -join '; ') + ")" } else { '' }
[Console]::Error.WriteLine("install-service.ps1: installed $InstalledBinary, $InstalledConfig, $InstalledState and the service $ServiceName$kept, and started nothing; install the agent's skill with gh skill install nickderobertis/printobserver printobserver --dir $InstalledSkills, run printobserver credential issue as yourself and put the api.credential_verifier line it prints into $InstalledConfig, edit the rest of $InstalledConfig, then run: Set-Service -Name $ServiceName -StartupType Automatic -Status Running")
