# The command surface

Every command the `printobserver` program has, one entry each. This document
covers what a command is made of, the four global options, the exit statuses,
and the commands — each with its arguments, its output and its failures.

Following a print from outside, `status` is no frame: take and open your own
frame with `printobserver look`, never naming the print — a look with
`--print-id` is printobserver's agent's — at each point
[Supervising from outside](common-operations.md#supervising-from-outside) names.

Nothing here is a list somebody maintains. The set of commands is one per
operation the server serves — but for the look at the printer, which the server
declares as the look's form with no print named and so is `look` without
`--print-id` rather than a command of its own — and each command's options are
that operation's own declared request — for an action or a spool command, the fields the contracts'
own vocabulary declares for that variant. The program writes that declaration out as
`surface.json` beside this document, and the check behind this document reads it
there — it is generated from the program rather than written by hand, and an
installed copy of these documents carries it too.

## What a command is made of

A command line is the program's name, one command, and that command's own
options. An option that takes a document takes it either as the document itself
or, under the same name with `-file` after it, as the path of a file carrying it.

**Where the server is and what authenticates to it are configuration, never
arguments.** They are read from a configuration file's `[client]` table, as
`server` and `credential`, and from the environment variables
`PRINTOBSERVER_SERVER` and `PRINTOBSERVER_CREDENTIAL`, which win over any file.
With no `--config`, the operator's own client configuration is read first — the
file `credential issue` writes, `printobserver/client.toml` under their
configuration home — and the server's own configuration file after it for
whatever the first left unnamed. `--config` names the one file read instead.
When both variables are set and no `--config` names a file, no file is read at
all. A supervision turn is configured exactly so: its environment names the
server and carries a credential minted for that turn alone, its commands take no
`--config`, and that credential acts as the agent, in that turn's session, on
that turn's print, and no other. No command takes either as an option, because
the closure that matters is the closure of the action surface: a path to a file
reaches no printer.

**A value that may be given more than once says so.** `printer-history`'s and
`events`' `--kinds`, `events`' `--exclude-kinds`, and `watch`'s `--kind`,
`--exclude-kind` and `--sample` are those: each one given names one more value.
Every other option is given at most once, and one given twice is refused.

**Every change carries a reason, and an empty one is none.** A command that
changes something takes `--reason`, and one given nothing but whitespace is
refused with `usage` before any request is made.

**Images are a path, never bytes.** Every answer that carries an image carries an
absolute path on the *server's* own filesystem. This program transports no image
content at all.

## The four global options

Every command takes these four and there is no fifth.

- `--json` — print the answer as the document the server sent rather than as
  labelled lines.
- `--config <path>` — read configuration from this file instead of the default.
- `--help` — print the whole command surface.
- `--version` — print this program's version.

## The exit statuses

A caller decides what to do next from the status before it reads a word, so each
class has a status of its own.

- `success` (0) — the command did what it was asked.
- `usage` (2) — the arguments name nothing this program does.
- `unreachable` (3) — nothing answered at the configured address.
- `unconfigured` (4) — nothing configured this program with a server to talk to, or the server refused the credential it was configured with; the message says where the credential is read from and that `credential issue` issues one.
- `rejected` (5) — the policy refused the action, the filament check refused a start, or the spool ledger refused a spool command, and the rejection is the answer. Beside it the program prints what to do next: for a value out of bounds, ask again inside the range the answer carries; for `insufficient_filament`, `unverified_spool` and `analysis_unavailable`, the spool, its figures and its mark or the file, and the commands that settle each; for `spool_refused`, the ledger's own words.
- `image-elsewhere` (6) — the answer named an image path, and no file is there on this host.
- `refused` (7) — the supervisor answered something this program will not act on, a `403` among them: a request whose `--actor` is not the identity its credential authenticated, which names another print than a turn's own, or which asks a turn's credential for `start-print` or `manifest-set`.

## The commands

### server

Runs the supervisor. This, `sign-in` and the two `credential` commands are the four commands that are not requests to an already-running one. `watch` is the one command that is requests to a running one without being one operation: it asks `events` again and again.

**Arguments.** None of its own; the four global options are the whole of it.

**Output.** The address it is serving on, on standard error, and then nothing until it stops.

**Failures.** `unconfigured` when the configuration file is absent, unreadable or incomplete, naming the field; `usage` when the arguments name nothing this program does.

### sign-in

Signs the supervisor's harness in, as the user it is run as — which is meant to be the user the service runs as. It reads the state directory and the harness from the server's own configuration file and nothing else, keeps the harness's sign-in in that harness's own directory under the state directory, and runs the harness's own interactive sign-in there on the terminal it was run from. Every supervision turn the server runs is pointed at the same directory. It starts no server and reaches no printer.

**Arguments.** None of its own. `--config` names the server's configuration file, and the default is the one the installer writes.

**Output.** One line on standard error naming the harness, its sign-in and the directory it is kept in, and then whatever the harness itself prints and asks. It exits with the harness's own status.

**Failures.** `unconfigured`, before anything is run, when the configuration file cannot be read for its state directory and its harness, when that harness is not one this program can sign in — naming it and the ones it can — when the directory cannot be created, and when the harness's program is not on the caller's path.

### credential issue

Issues the operator a credential: 32 bytes of the operating system's secure random source, written with the server's address into the operator's own client configuration — `printobserver/client.toml` under their configuration home (`$XDG_CONFIG_HOME`, else `$HOME/.config`, on Linux; `$HOME/Library/Application Support` on macOS; `%APPDATA%` on Windows), private to them — which every command reads first. Run it as yourself, unprivileged. It reaches no server.

**Arguments.**

- `--replace` — replace an operator configuration already there; without it, one that is there is left alone and the command is refused. The old credential stops working once the server is given the new verifier and restarted.

It writes that file and no other, so it takes no `--config`: a path somebody named could be one other users can read. The address written is `PRINTOBSERVER_SERVER` when that is set, and `http://127.0.0.1:8420` otherwise.

**Output.** One line for the server's configuration, `api.credential_verifier = "sha256:…"`, the SHA-256 of the credential, followed by comment lines saying where to put it — above the configuration's first table — and to restart the service. The credential itself is never printed. With `--json`, a document carrying `credential_verifier` and `client_config`.

**Failures.** `unconfigured` when a configuration is already there and `--replace` was not given, when `PRINTOBSERVER_SERVER` names no address, when there is no configuration home to write into, or when the file cannot be written — a configuration already there is then left as it was; `refused` when the random source refuses; `usage` when given `--config`.

### credential verifier

Prints the verifier of the one credential standard input carries — for a credential an operator chose themselves, or the plaintext an older `api.credential` holds. A credential chosen by hand should be long and random: a verifier of a short or guessable one can be searched offline. It reaches no server and writes nothing.

**Arguments.** None of its own; the credential is read from standard input, never from an argument, and one line terminator after it is set aside.

**Output.** The same `api.credential_verifier = "sha256:…"` line `credential issue` prints, and never the credential. With `--json`, a document carrying `credential_verifier`.

**Failures.** `usage` when standard input carries nothing a credential can be — empty, more than one line, a control character, not text — quoting none of it, and when given `--config`, since it reads no configuration.

### prints

Every print the supervisor holds, most recently opened first, and which of them the printer's current job belongs to. It is where the `--print-id` every other print command takes comes from.

Reached at `GET /v1/prints`.

**Arguments.** None of its own; the four global options are the whole of it.

**Output.** Every print record, and `active` — the ID of the print the printer's current job belongs to — when the printer reports a job it is printing or has paused. When no open print carries that job's file name, reading this opens one for it and names it; reading again while the same job runs opens nothing further. An open print's recorded state is `printing` whether or not the printer is paused now; `status` reads what the printer is doing. When the printer cannot be read, the prints are still listed and `active` is absent.

**Failures.** `unreachable` when nothing answers at the configured address; `refused` when the supervisor answers something this program will not act on.

### status

What the print and the machine are doing right now.

Reached at `GET /v1/prints/{print_id}/status`.

**Arguments.**

- `--print-id` — the print this command is about (required).

**Output.** The print record, a printer snapshot and a job snapshot when one could be taken, the supervision session watching it when one is, every bounded intervention still in force, and the failure detector's status as `detector`: `scoring_nothing_flagged` while Obico's own record of the print shows it scoring this print and no failure alert of Obico's has arrived for it, `scoring_flagged` once one has, `available` when there is no such evidence and the detector's health check answers, `unavailable` when it does not, and `unchecked` when there is no evidence of any kind. `since` is when the status became what it is, `null` while `unchecked`; a scoring status names a failing health check beside it as `probe_failure`, and any other says why Obico's record is not being read as `scoring_unread`. The two scoring statuses and the two fields beside them are new: a client that knew only `available`, `unavailable` and `unchecked` reads the detector's status afresh.

**Failures.** `unreachable` when nothing answers at the configured address; `refused` when the supervisor answers something this program will not act on.

### context

Everything one supervision turn is given about a print, in one read.

Reached at `GET /v1/prints/{print_id}/context`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--since` — the newest event already read, which the last answer named as `newest_event`: only the events after it are answered (optional).

**Output.** The print's context, each fact once and as it is now — the print's state, the heaters, the effective bounds, the active interventions, the settings the operator keeps (`held_settings`), the chamber fans' reading while it is under 60 seconds old (`printer_fans`), the failure detector's status, the recent events (each what happened and what it changed), the newest event's identifier and the slicer's plan at the job's position, under `slicer`: the layer, counting the first as 1, its height and the last layer's, what the layer lays material as, and the slicer's own minutes left — and the absolute path on the server's own host where the latest image was materialized.

**Failures.** `image-elsewhere` when that path names no file on the host this command ran on: the rest of the answer is printed and the path is replaced by a line saying why. `refused` when `--since` names none of the print's events. `unreachable` and `refused` as for every command.

### image

One image record, and where its bytes are.

Reached at `GET /v1/images/{image_id}`.

**Arguments.**

- `--image-id` — the image this command is about (required).

**Output.** The image record and the absolute path on the server's own host where its bytes are. No route of this system answers image bytes.

**Failures.** `image-elsewhere` when the path names no file here; `unreachable` and `refused` as for every command.

### history

The print's events, newest first.

Reached at `GET /v1/prints/{print_id}/history`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--limit` — how many events to answer, newest first (optional).

**Output.** Every event of the print, newest first, each with its kind and its payload.

**Failures.** `unreachable` and `refused` as for every command.

### events

The event log after a cursor, oldest first in the order it was stored, waiting for an event to pass. `watch` follows it as one stream.

Reached at `GET /v1/events`.

**Arguments.**

- `--after` — the event to read after; without it the read starts after the newest event stored, or with `--print-id` at that print's first event (optional).
- `--print-id` — scope the read to that print's events and every event belonging to no print (optional).
- `--kinds` — one kind to pass; give it again for another (optional, repeatable).
- `--exclude-kinds` — one kind never to pass; give it again for another (optional, repeatable).
- `--wait-s` — how many seconds to wait, 0 to 60, for an event to pass, answering the moment one is stored (optional; 0 by default).
- `--limit` — how many events to answer, 1 to 500 (optional; 100 by default).

**Output.** `events`, each exactly as `history` prints it; `cursor`, the last event the read examined, passing or not, to give as `--after` next; and with `--print-id`, `print_ended` — the print's end as stored, its `print_ended` event's `event_id`, `received_at` and `outcome`, whatever the kind filters say — or `null` while the print is open.

**Failures.** `refused` for a malformed kind, a `--wait-s` or `--limit` out of range, an `--after` naming no event and a `--print-id` naming no print, each named; for a supervision turn's credential, a read naming no print or another print. `unreachable` and `refused` as for every command.

### look

A fresh look at the print, as it is now rather than when its event arrived — or,
with no `--print-id`, at the printer: the way to get a frame on demand before a
print, between prints and after one, the bed check before a start among them.

Reached at `GET /v1/prints/{print_id}/look`, and with no print named at
`GET /v1/look`.

**Arguments.**

- `--print-id` — the print this command is about (optional; without it the look is the printer's, belongs to no print, and waits on nothing a print's agent is owed).
- `--wait-s` — how many seconds to wait first, at most 90, returning the moment an event arrives for the print's running turn; a look at the printer waits them out (optional; a longer wait is refused rather than shortened).

**Output.** The look as it was written into the print's history — or the printer's, carrying no print — the events that arrived while it waited, the frame the camera gave and the absolute path on the server's own host it was stored at, the printer and the job as they are now, and whether the print is held by the detector's pause. A look at the printer carries nothing under `arrived` and is never paused by the detector. With no camera configured, or one that gave no frame, the frame and its path are absent. A camera answering a server error is asked again, three more times half a second apart, each answer written down as a `camera_retry`, before the look is answered without a frame. `image_path` is the image to open and `image_note` says which it is and why. A look at a print is shown the three-panel check image when that image can be trusted: panel 1 is the frame with this layer's planned toolpath drawn where it sits in the camera's view, coloured by extrusion kind — lines that are the plan, never plastic, grey for the part layer under a layer laying only support — bold in its kind's colour where the job has sent it and thin light grey where it is still to print, and thin and dashed where the head or gantry stands between it and the camera wherever along the plan's queued moves the head is, so a part can still be held against its walls there; the image carries no text of the layer's: `image_note` names the layer and its height, the colour expected there, the next planned colour change or the one just made, how much of the layer is sent and which kinds, how much of it is hidden and where the queued moves reach, and what each colour drawn means; panel 2 a close-up of where the part should be, and panel 3 the previous check's view. It can be trusted when the server's configuration names the camera's calibration as `[camera] calibration`, the file `tools/camera-calibration` fits once per printer; the print's G-code names the layer and the object laid at the job's position; the print's first-layer alignment passed — the printed first layer clearly found on a check's own frame, the correction it puts in force being its shift when that frame stood within one layer of the first — and the frame is the calibration's size and stream, its landmarks where the calibration has them; and the printer does not report the print paused. A frame whose landmarks show the camera has moved since its calibration is drawn on not at all, whatever its first layer showed: it is shown the whole frame with `calibration_stale`, and the camera wants recalibrating. Otherwise it is shown the whole camera frame, scaled to fit 1280x720 and uncropped, and the note says why. A look at the printer is shown that whole frame as panel 1 — dimmed beyond the sheet and its clips, because only what lies on the sheet or its clips counts, where the sheet's whole outline is found, and dimmed nowhere, the note saying so, where only part of it is, as behind the gantry — over panel 2, a close-up of the build sheet's edges and clips at twice its scale, cut from the full frame, each edge unrolled into a strip named by the way it faces, outside up and sheet down, over panel 3, each of the sheet's corners the frame shows, where its clips stand, as the frame shows it at four times panel 1's scale or more and never under three times the frame's own, so a strand by a clip, however pale, is looked at close; the sheet is located through the calibration where it fits the frame, and otherwise in the frame itself, and where no sheet is found the whole frame is shown alone, nothing in it dimmed, and the note says so. `image_kind` says which image it is, `three_panel` or `whole_frame`, and `image_fallback` why it is the whole frame: a `code` — `alignment_pending`, `alignment_inconclusive`, `landmarks_not_found`, `view_refit_rejected`, `calibration_stale`, `paused` and the rest — and the note's own sentence as `message`.

**Failures.** `image-elsewhere` when the frame's path names no file on the host this command ran on: the rest of the answer is printed and the path is replaced by a line saying why. `refused` for a wait over 90, and for a supervision turn's credential asking for a look at the printer, which is the operator's. `unreachable` and `refused` as for every command.

### manifest-get

The manifest a print is running under.

Reached at `GET /v1/prints/{print_id}/manifest`.

**Arguments.**

- `--print-id` — the print this command is about (required).

**Output.** The manifest when the print has one, and every range that manifest asked wider than the safety envelope allows, narrowed to the envelope's.

**Failures.** `unreachable` and `refused` as for every command.

### manifest-set

Replace the manifest a print runs under. It carries a reason because a manifest narrows what any actor may ask for, so replacing one changes the bounds rather than annotating them.

Reached at `PUT /v1/prints/{print_id}/manifest`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--manifest` — the manifest itself, as JSON (required).
- `--manifest-file` — the path of a file carrying that JSON instead (optional).

**Output.** The manifest as it now stands, and its narrowings.

**Failures.** The request is refused before anything is written when it carries no reason. `unreachable` and `refused` as for every command.

### spools

Every spool the ledger holds, the retired ones only when asked for, each beside one line saying what it holds — and the charges a tool is holding after a filament change nobody has confirmed.

Reached at `GET /v1/spools`.

**Arguments.**

- `--include-retired` — `true` to list the retired spools too (optional; left out, they are not listed).

**Output.** `at_a_glance` first: one line per spool, in the order `spools` lists them — `<name> | <material> | <remaining> g of <initial> g left | on tool <n>`, or `| not loaded`, then `| verified`, or `| unverified: <the oldest mark's reason>` followed by `(+<k> more)` when the spool holds more marks, with `| retired` at the end of a retired spool's line and both figures to one decimal. Then `pending`, every charge held for a tool after an unconfirmed filament change — what the next spool loaded onto that tool is charged — and `spools`, every spool's whole record, most recently registered first.

**Failures.** `unreachable` and `refused` as for every command.

### spool

One spool, retired or not, and the newest twenty of the printer's own events that name it.

Reached at `GET /v1/spools/{spool_id}`.

**Arguments.**

- `--spool-id` — the spool this command is about (required).

**Output.** The spool's whole record — what it held full and holds now, its diameter, density and tare, the tool it is on, when it was registered and retired, and every mark that puts its figure in doubt — and `recent`, the newest twenty events naming it, newest first.

**Failures.** `refused` for a spool nothing holds, which the server answers `404`. `unreachable` and `refused` as for every command.

### printer-history

The printer's own history, newest first, a page at a time: every print started and ended, every charge of filament, every spool command and every refusal of one, every filament check a start made, every filament change signalled, and every print the printer counted that nothing watched. A print's own `history` is that print's events; this is the printer's.

Reached at `GET /v1/history`.

**Arguments.**

- `--kinds` — one kind to read, and it may be given more than once, each another kind (optional; left out, every kind). The kinds are `print_started`, `print_ended`, `filament_consumed`, `spool_registered`, `spool_loaded`, `spool_unloaded`, `spool_adjusted`, `spool_retired`, `spool_command_rejected`, `spool_unverified`, `filament_change_signalled`, `unaccounted_print`, `preflight_checked`, `charge_pended`, `print_untracked`, `file_tally_rebaselined`, `printer_connection_changed`, `printer_reset`, `unattended_printer_activity`, `detector_health_changed`, `recovery_requested`, `recovery_executed`, `recovery_rejected`, `bed_clear_asserted` and `camera_checked`; any other is refused.
- `--since` — the earliest instant to read from, inclusive, in RFC 3339 (optional).
- `--until` — the latest instant to read to, inclusive (optional).
- `--spool-id` — only the events naming this spool (optional).
- `--before` — only the events older than this one: the `next` a page answers (optional).
- `--limit` — how many events to answer (optional; 100 when left out, and more than 1,000 is refused).

**Output.** `events`, newest first, and `next`, the cursor to give as `--before` for the following, older page — absent on the last page.

**Failures.** `refused` for a kind outside this list, a limit above 1,000, or an instant or identifier spelled any other way. `unreachable` and `refused` as for every command.

### preflight

Whether the spools loaded hold enough for one file, whether the file was sliced for the material of the spool on tool 0, and — given a sheet — whether that sheet suits it, read now. It records nothing, starts nothing and waits for no analysis.

Reached at `GET /v1/preflight`.

**Arguments.**

- `--file-name` — the file, as the printer names it (required).
- `--sheet` — the build sheet a start would declare, such as `smooth-pei` or `textured-pei`; left out, no sheet result is reported (optional).

**Output.** For each tool `OctoPrint`'s analysis of the file says it feeds: the spool loaded there and its name, what the print needs from it in grams, the buffer asked beyond that, what the spool holds, the spool's marks, and a verdict — `passed`, `insufficient`, `unverified_spool` or `unchecked`, the last for a tool no tracked spool is on — and the worst of them for the whole print. A file with no analysis yet answers `no_analysis` for every loaded spool, or `unverified_spool` for one in doubt. Beside them, `material` compares the `filament_type` the file's own settings name for tool 0 with the spool loaded there, and `sheet`, when one was given, compares it with the sheets the server's table allows that material on: each `passed`, `refused` or `unchecked`, carrying what it compared.

**Failures.** `refused` for a file name the printer could not have. `unreachable` and `refused` as for every command.

### pause

Pause the print. Valid only while the printer is printing.

Reached at `POST /v1/prints/{print_id}/actions/pause`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason, the value asked for and the range allowed, which is what a second request is composed from. `refused` when the policy accepted it and the machine did not. `unreachable` when nothing answers at the configured address.

### resume

Resume the print. Valid only while the printer is paused.

Reached at `POST /v1/prints/{print_id}/actions/resume`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--user-approved` — written `--user-approved true` to say a person approved this resume (optional). Only an operator's counts. While the printer has stopped a print by itself and `OctoPrint` holds it paused, a resume without it is refused `resume_not_approved`; an ordinary resume does not need it.

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; what the printer said, when the request reached it and it refused; and, for an operator's resume, `resume`, the `check-resume` answer it was decided on: the nozzle's temperature, and whether the printer warms it first.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason, the value asked for and the range allowed, which is what a second request is composed from. While the printer has stopped a print by itself, the reason is `continue_at_printer`, its message giving the steps at the printer, or `resume_not_approved`; and `pause_state_changing` while `OctoPrint` is still pausing or resuming. `nozzle_not_ready` when the nozzle is cold under a pause the firmware is not known to hold itself: nothing is sent, and its message says what to do at the printer, in order. `refused` when the policy accepted it and the machine did not. `unreachable` when nothing answers at the configured address.

### cancel

Cancel the print. Valid while the printer is printing or paused.

Reached at `POST /v1/prints/{print_id}/actions/cancel`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason, the value asked for and the range allowed, which is what a second request is composed from. `refused` when the policy accepted it and the machine did not. `unreachable` when nothing answers at the configured address.

### start-print

Start a print of a named file, bounded by a manifest. Valid only while the printer is operational. When no print is open after the start reads the printer, it opens one for the file, and `record.print_id` in the output names it: act on that print afterwards.

Reached at `POST /v1/prints/{print_id}/actions/start_print`.

**Arguments.**

- `--print-id` — the print this command is about (optional): a first start names none, and is made under one this program mints.
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--file-name` — the file to print, as the printer names it (required).
- `--manifest` — the manifest itself, as JSON (required).
- `--manifest-file` — the path of a file carrying that JSON instead (optional).
- `--override-filament-check` — written `--override-filament-check true` to start despite a spool too short or in doubt, or a file `OctoPrint` has not analysed, with this start's reason as the override's (optional). Only an operator's override counts; it is recorded on the action and on the filament check the start made.
- `--override-material-check` — written `--override-material-check true` to start despite a file sliced for another material than the spool on tool 0, or naming none (optional). Only an operator's override counts, recorded as the filament one is.
- `--override-sheet-check` — written `--override-sheet-check true` to start despite a declared sheet the server's table does not allow the loaded material on (optional). Only an operator's override counts, and none lets through a manifest that declares no sheet.
- `--reason` — why this change is being made, in the actor's own words (required).

The manifest must carry `file_name`, `material`, `nozzle_diameter_mm`, `slicer_profile`, `allowed` and `metadata`, and a start needs `sheet` too: `slicer_profile` is the slicer profile the request gave, `allowed` may be `{}` and `metadata` may be `{}`. A manifest leaving one out is refused naming it. One whole start:

```text
$ printobserver start-print --actor operator --file-name FILE --manifest '{"file_name":"FILE","material":"PLA","nozzle_diameter_mm":0.4,"slicer_profile":"PROFILE","sheet":"smooth-pei","allowed":{},"metadata":{}}' --reason "the camera's frame shows a clear bed and the smooth PEI sheet, which suits the loaded PLA"
```

The manifest names the build sheet the print goes down on in `sheet` — one of the ids the server's sheet table names — and a start whose manifest names none is refused whatever it overrides. It may name, in `camera_check`, the `id` of a `check-camera` made on that sheet: a start naming one is refused unless that check found the camera `aligned` on the same sheet, and no override lets it through. A print started under one is shown the three-panel image through that check's correction from its first check that names a layer, rather than once its first layer is clearly found; its first-layer judgements are still recorded but no longer decide which image is shown, and only landmarks moved again beyond the check's own fall back to the whole frame, with nothing paused.

Before the machine is asked, the start checks the spools loaded against what `OctoPrint`'s analysis of the file says each tool needs, waiting for that analysis when the file has none yet and a tool holds a tracked spool. It checks the `filament_type` the file's own settings name for tool 0 against the material of the spool loaded there, and the declared sheet against the sheets the server's `[sheets.allowed]` table allows that material on. In the default mode a start is refused while a loaded spool holds less than the print needs plus its buffer, while its figure is in doubt, while the file still has no analysis, while the file was sliced for another material or names none, or while the table does not allow the material on the sheet; the server's `[spools]` table can set it to warn instead, or to check nothing.

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses, and when the filament check does: `insufficient_filament`, `unverified_spool` or `analysis_unavailable`, the record carrying the spool, its name and its figures, or the file and how long the start waited. The printer is not started, and the program says beside the record what settles it — load a spool holding enough, weigh the spool and run `adjust-spool`, start again once `OctoPrint` has analysed the file, or start again with `--override-filament-check true`. And when the material check does, `material_refused`, naming what the file was sliced for and what the spool is, or the file naming none, settled by loading the right spool or with `--override-material-check true`; when the sheet check does, `sheet_refused`, naming the sheet, the material and the sheets allowed, settled by the right sheet or with `--override-sheet-check true`; and `sheet_not_declared` for a manifest naming no `sheet`, which no override settles; and `camera_check_refused` for a `camera_check` that is `unknown`, `not_aligned`, or of `other_sheet` than the manifest's, settled by checking the camera again on the sheet that is down. `refused` when the policy accepted it and the machine did not. `unreachable` when nothing answers at the configured address.

### set-feedrate-factor

Set the feedrate multiplier. Bounded, and temporary when a duration is given.

Reached at `POST /v1/prints/{print_id}/actions/set_feedrate_factor`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--duration-s` — how long the change stands for, in whole seconds (optional).
- `--factor` — the multiplier asked for (required).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason, the value asked for and the range allowed, which is what a second request is composed from. `refused` when the policy accepted it and the machine did not. `unreachable` when nothing answers at the configured address.

### set-flowrate-factor

Set the flowrate multiplier. Bounded, and temporary when a duration is given.

Reached at `POST /v1/prints/{print_id}/actions/set_flowrate_factor`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--duration-s` — how long the change stands for, in whole seconds (optional).
- `--factor` — the multiplier asked for (required).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason, the value asked for and the range allowed, which is what a second request is composed from. `refused` when the policy accepted it and the machine did not. `unreachable` when nothing answers at the configured address.

### set-tool-target-c

Set one tool's target temperature. Bounded, and temporary when a duration is given.

Reached at `POST /v1/prints/{print_id}/actions/set_tool_target_c`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--duration-s` — how long the change stands for, in whole seconds (optional).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--target-c` — the temperature asked for, in degrees Celsius (required).
- `--tool` — which tool the adjustment is about (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason, the value asked for and the range allowed, which is what a second request is composed from. `refused` when the policy accepted it and the machine did not. `unreachable` when nothing answers at the configured address.

### set-bed-target-c

Set the bed's target temperature. Bounded, and temporary when a duration is given.

Reached at `POST /v1/prints/{print_id}/actions/set_bed_target_c`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--duration-s` — how long the change stands for, in whole seconds (optional).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--target-c` — the temperature asked for, in degrees Celsius (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason, the value asked for and the range allowed, which is what a second request is composed from. `refused` when the policy accepted it and the machine did not. `unreachable` when nothing answers at the configured address.

### set-fan-percent

Set the fan percentage. Bounded, and temporary when a duration is given.

Reached at `POST /v1/prints/{print_id}/actions/set_fan_percent`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--duration-s` — how long the change stands for, in whole seconds (optional).
- `--percent` — the percentage asked for (required).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason, the value asked for and the range allowed, which is what a second request is composed from. `refused` when the policy accepted it and the machine did not. `unreachable` when nothing answers at the configured address.

### restore-chamber

Send the chamber's standing target and fan mode to the printer again: a person's own target and fan speed where one of theirs went through `OctoPrint` after the file's, and otherwise the file's own target with the fans handed back to the printer. It takes no value, and is done only once `OctoPrint`'s terminal shows each command going out.

Reached at `POST /v1/prints/{print_id}/actions/restore_chamber`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason. `refused` when the policy accepted it and the machine did not: `OctoPrint`'s chamber endpoint answers `409` while its printer profile says the printer has no heated chamber, and a command its terminal shows dropped is recorded as failed with `OctoPrint`'s own reason, never as done. `unreachable` when nothing answers at the configured address.

### set-chamber-fan

Hold the chamber's fans at a percentage. Bounded, and temporary when a duration is given: its expiry puts back the fan mode that stood before it, the fans running on their own included.

Reached at `POST /v1/prints/{print_id}/actions/set_chamber_fan`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--duration-s` — how long the change stands for, in whole seconds (optional).
- `--percent` — the percentage asked for (required).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason, the value asked for and the range allowed, which is what a second request is composed from. `refused` when the policy accepted it and the machine did not, a command `OctoPrint`'s terminal shows dropped included. `unreachable` when nothing answers at the configured address.

### acknowledge-failure

Write down what was made of a failure event, and what should happen next. It asks nothing of the machine and is valid from every state.

Reached at `POST /v1/prints/{print_id}/actions/acknowledge_failure`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--disposition` — what should happen next (required).
- `--event-id` — the failure event being acknowledged (required).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision; the bounded intervention it opened, when it opened one; and what the printer said, when the request reached it and it refused.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason, the value asked for and the range allowed, which is what a second request is composed from. `refused` when the policy accepted it and the machine did not, and for a supervision turn's credential before that turn has run `look`, saying so; a turn handed its event's image is allowed no look, and that image counts as its look. `unreachable` when nothing answers at the configured address.

### close-print

Close a print record printobserver left open, with the outcome you judge it ended with. It asks nothing of the machine and charges no spool. It is refused while the printer shows the record's file printing, paused or cancelling, and while an adjustment of the print still stands; a printer that cannot be read refuses nothing. The operator's alone: a configuration granting it to the agent is refused at start.

Reached at `POST /v1/prints/{print_id}/actions/close_print`.

**Arguments.**

- `--print-id` — the print this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--outcome` — how the print ended: `completed`, `cancelled`, `failed` or `interrupted` (required).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The action record, carrying the request, who asked, the reason and the policy's decision. The record's end, its `print_ended` and its closed session are read back with `status` and `history`.

**Failures.** `rejected` when the policy refuses: the answer is still the record, and it carries the rejection's reason — `print_already_ended`, `print_still_active` with the state, or `intervention_still_active` with the intervention. `unreachable` when nothing answers at the configured address.

### register-spool

Register one spool on the shelf.

Reached at `POST /v1/spools/actions/register_spool`.

**Arguments.**

- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--name` — your own label for it (required).
- `--material` — the material, such as `PLA` (required).
- `--color` — the filament's colour (optional).
- `--diameter-mm` — the filament's diameter (optional; 1.75 when left out).
- `--density-g-cm3` — the material's density (optional; the known density of the material when left out, and a material with none known is refused).
- `--initial-g` — the net filament on the spool when full, in grams (required).
- `--remaining-g` — the filament on it now (optional; the full figure when left out).
- `--tare-g` — the empty spool's own weight, which a scale reading needs (optional).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The spool command's answer: its `decision`, the spool as the command left it, and every event it wrote, in order.

**Failures.** `rejected` when the actor may not ask for it — `actor_may_not_request`, which the safety envelope's grants decide, and a supervision turn's agent is granted no spool command — or when the ledger will not carry it out — `spool_refused`, whose tagged `cause` names why and the spool, tool, field or material it is about, and whose `message` says what to do instead, and which the program prints beside the record. Both are recorded. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not. `unreachable` when nothing answers at the configured address.

### load-spool

Load a spool onto a tool. Onto an occupied tool it is a swap, and the spool there is unloaded in the same write. During a print, what the tool fed up to now is charged to the spool that was feeding it. After a filament change nobody confirmed, loading another spool takes every charge held for that tool; naming the spool already there confirms it was never swapped.

Reached at `POST /v1/spools/{spool_id}/actions/load_spool`.

**Arguments.**

- `--spool-id` — the spool this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--tool` — the tool, in the printer's own numbering (required).

**Output.** The spool command's answer: its `decision`, the spool as the command left it, and every event it wrote, in order.

**Failures.** `rejected` when the actor may not ask for it — `actor_may_not_request`, which the safety envelope's grants decide, and a supervision turn's agent is granted no spool command — or when the ledger will not carry it out — `spool_refused`, whose tagged `cause` names why and the spool, tool, field or material it is about, and whose `message` says what to do instead, and which the program prints beside the record. Both are recorded. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not. `unreachable` when nothing answers at the configured address.

### unload-spool

Unload a spool from its tool. During a print, what the tool fed up to now is charged to it first.

Reached at `POST /v1/spools/{spool_id}/actions/unload_spool`.

**Arguments.**

- `--spool-id` — the spool this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The spool command's answer: its `decision`, the spool as the command left it, and every event it wrote, in order.

**Failures.** `rejected` when the actor may not ask for it — `actor_may_not_request`, which the safety envelope's grants decide, and a supervision turn's agent is granted no spool command — or when the ledger will not carry it out — `spool_refused`, whose tagged `cause` names why and the spool, tool, field or material it is about, and whose `message` says what to do instead, and which the program prints beside the record. Both are recorded. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not. `unreachable` when nothing answers at the configured address.

### adjust-spool

Correct a spool's figure: from what is left, or from a scale reading of the whole spool, which its tare turns into what is left. Give exactly one of the two. A correction clears every mark on the spool.

Reached at `POST /v1/spools/{spool_id}/actions/adjust_spool`.

**Arguments.**

- `--spool-id` — the spool this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--gross-g` — a scale reading of the spool, in grams (optional; needs the spool's tare).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--remaining-g` — the filament left, in grams (optional).

**Output.** The spool command's answer: its `decision`, the spool as the command left it, and every event it wrote, in order.

**Failures.** `rejected` when the actor may not ask for it — `actor_may_not_request`, which the safety envelope's grants decide, and a supervision turn's agent is granted no spool command — or when the ledger will not carry it out — `spool_refused`, whose tagged `cause` names why and the spool, tool, field or material it is about, and whose `message` says what to do instead, and which the program prints beside the record. Both are recorded. A command giving both figures or neither, and a scale reading of a spool registered with no tare, are `spool_refused`. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not. `unreachable` when nothing answers at the configured address.

### retire-spool

Retire a spool. A retired spool takes no further command, and is listed only when the retired ones are asked for.

Reached at `POST /v1/spools/{spool_id}/actions/retire_spool`.

**Arguments.**

- `--spool-id` — the spool this command is about (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The spool command's answer: its `decision`, the spool as the command left it, and every event it wrote, in order.

**Failures.** `rejected` when the actor may not ask for it — `actor_may_not_request`, which the safety envelope's grants decide, and a supervision turn's agent is granted no spool command — or when the ledger will not carry it out — `spool_refused`, whose tagged `cause` names why and the spool, tool, field or material it is about, and whose `message` says what to do instead, and which the program prints beside the record. Both are recorded. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not. `unreachable` when nothing answers at the configured address.

### recover-status

What every recovery action is checked against now, and what each would meet: the printer's state, whether Z is trusted and since when or why not, the head's position (only while Z is trusted), every heater, what the last print laid down — its tallest part and its footprint, read from its own G-code up to its last recorded file position — the print paused under the printer and whether it may still resume, where Z is homed and whether homing it sweeps the bed, and each action's allowance or refusal for the caller.

Reached at `GET /v1/printer/recovery`.

**Arguments.** None.

**Output.** `RecoveryStatus`: `state`, `z_trust`, `position`, `temperatures`, `last_print`, `paused_print`, `z_home` and `actions`.

**Failures.** `unreachable` when nothing answers at the configured address.

### recover-lift

Move the nozzle away from the bed by a distance, never past `recovery.max_z_mm` while Z is trusted. Allowed whenever no print is running.

Reached at `POST /v1/printer/recovery/recover_lift`.

**Arguments.**

- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--mm` — how far, above zero and at most `recovery.max_lift_mm` (required).

**Output.** The recovery's answer: the `action` asked for, its `decision` — `executed` with what the printer made of it, or `rejected` with why — a `detail` sentence, and the `recovery_requested` and `recovery_executed` or `recovery_rejected` events it wrote, with no print.

**Failures.** `rejected` when the server refuses it: the answer's `decision` is `rejected`, carrying one of `actor_may_not_request`, `print_running`, `printer_unreachable`, `z_untrusted`, `insufficient_clearance` with the nozzle's Z, the part's height and the margin, `out_of_bounds` with the field, the value and the range, `assertion_required`, `recovery_not_configured` or `printer_cannot`, and `detail` says what would let it go ahead; every refusal is recorded as `recovery_rejected`. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not, or for the printer refusing what was asked. `unreachable` when nothing answers at the configured address.

### recover-cool

Set every heater's target to zero. Allowed whenever no print is running.

Reached at `POST /v1/printer/recovery/recover_cool`.

**Arguments.**

- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).


**Output.** The recovery's answer: the `action` asked for, its `decision` — `executed` with what the printer made of it, or `rejected` with why — a `detail` sentence, and the `recovery_requested` and `recovery_executed` or `recovery_rejected` events it wrote, with no print.

**Failures.** `rejected` when the server refuses it: the answer's `decision` is `rejected`, carrying one of `actor_may_not_request`, `print_running`, `printer_unreachable`, `z_untrusted`, `insufficient_clearance` with the nozzle's Z, the part's height and the margin, `out_of_bounds` with the field, the value and the range, `assertion_required`, `recovery_not_configured` or `printer_cannot`, and `detail` says what would let it go ahead; every refusal is recorded as `recovery_rejected`. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not, or for the printer refusing what was asked. `unreachable` when nothing answers at the configured address.

### recover-fan

Set the part-cooling fan. Allowed whenever no print is running.

Reached at `POST /v1/printer/recovery/recover_fan`.

**Arguments.**

- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--percent` — the percentage, from 0 to 100 (required).

**Output.** The recovery's answer: the `action` asked for, its `decision` — `executed` with what the printer made of it, or `rejected` with why — a `detail` sentence, and the `recovery_requested` and `recovery_executed` or `recovery_rejected` events it wrote, with no print.

**Failures.** `rejected` when the server refuses it: the answer's `decision` is `rejected`, carrying one of `actor_may_not_request`, `print_running`, `printer_unreachable`, `z_untrusted`, `insufficient_clearance` with the nozzle's Z, the part's height and the margin, `out_of_bounds` with the field, the value and the range, `assertion_required`, `recovery_not_configured` or `printer_cannot`, and `detail` says what would let it go ahead; every refusal is recorded as `recovery_rejected`. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not, or for the printer refusing what was asked. `unreachable` when nothing answers at the configured address.

### recover-heat

Heat one tool, inside the safety envelope's range for it. Needs Z trusted and the nozzle `recovery.clearance_margin_mm` above the last print's tallest part, or the operator's word that it is clear — given here, or standing from `bed-clear`.

Reached at `POST /v1/printer/recovery/recover_heat`.

**Arguments.**

- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--tool` — the tool, in the printer's own numbering (required).
- `--target-c` — the target, in degrees Celsius (required).
- `--clearance-asserted` — `true` for the operator's word that the nozzle is clear of the part; the agent's never counts (optional; false when left out).

**Output.** The recovery's answer: the `action` asked for, its `decision` — `executed` with what the printer made of it, or `rejected` with why — a `detail` sentence, and the `recovery_requested` and `recovery_executed` or `recovery_rejected` events it wrote, with no print.

**Failures.** `rejected` when the server refuses it: the answer's `decision` is `rejected`, carrying one of `actor_may_not_request`, `print_running`, `printer_unreachable`, `z_untrusted`, `insufficient_clearance` with the nozzle's Z, the part's height and the margin, `out_of_bounds` with the field, the value and the range, `assertion_required`, `recovery_not_configured` or `printer_cannot`, and `detail` says what would let it go ahead; every refusal is recorded as `recovery_rejected`. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not, or for the printer refusing what was asked. `unreachable` when nothing answers at the configured address.

### recover-park

Move the head to `recovery.park_xy`. Needs Z trusted and the clearance a heat needs.

Reached at `POST /v1/printer/recovery/recover_park`.

**Arguments.**

- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--clearance-asserted` — `true` for the operator's word that the nozzle is clear of the part; the agent's never counts (optional; false when left out).

**Output.** The recovery's answer: the `action` asked for, its `decision` — `executed` with what the printer made of it, or `rejected` with why — a `detail` sentence, and the `recovery_requested` and `recovery_executed` or `recovery_rejected` events it wrote, with no print.

**Failures.** `rejected` when the server refuses it: the answer's `decision` is `rejected`, carrying one of `actor_may_not_request`, `print_running`, `printer_unreachable`, `z_untrusted`, `insufficient_clearance` with the nozzle's Z, the part's height and the margin, `out_of_bounds` with the field, the value and the range, `assertion_required`, `recovery_not_configured` or `printer_cannot`, and `detail` says what would let it go ahead; every refusal is recorded as `recovery_rejected`. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not, or for the printer refusing what was asked. `unreachable` when nothing answers at the configured address.

### recover-home-xy

Home X and Y. Needs Z trusted and the clearance a heat needs.

Reached at `POST /v1/printer/recovery/recover_home_xy`.

**Arguments.**

- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--clearance-asserted` — `true` for the operator's word that the nozzle is clear of the part; the agent's never counts (optional; false when left out).

**Output.** The recovery's answer: the `action` asked for, its `decision` — `executed` with what the printer made of it, or `rejected` with why — a `detail` sentence, and the `recovery_requested` and `recovery_executed` or `recovery_rejected` events it wrote, with no print.

**Failures.** `rejected` when the server refuses it: the answer's `decision` is `rejected`, carrying one of `actor_may_not_request`, `print_running`, `printer_unreachable`, `z_untrusted`, `insufficient_clearance` with the nozzle's Z, the part's height and the margin, `out_of_bounds` with the field, the value and the range, `assertion_required`, `recovery_not_configured` or `printer_cannot`, and `detail` says what would let it go ahead; every refusal is recorded as `recovery_rejected`. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not, or for the printer refusing what was asked. `unreachable` when nothing answers at the configured address.

### recover-home-z

Home Z, after which Z is trusted. Needs the operator's word that the bed is clear — given here, or standing from `bed-clear` — and is never granted to the agent; the refusal says whether homing Z brings a gantry down over the whole bed.

Reached at `POST /v1/printer/recovery/recover_home_z`.

**Arguments.**

- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).
- `--bed-clear-asserted` — `true` for the operator's word that homing Z meets nothing on the bed (optional; false when left out, which is refused `assertion_required` unless a `bed-clear` stands).

**Output.** The recovery's answer: the `action` asked for, its `decision` — `executed` with what the printer made of it, or `rejected` with why — a `detail` sentence, and the `recovery_requested` and `recovery_executed` or `recovery_rejected` events it wrote, with no print.

**Failures.** `rejected` when the server refuses it: the answer's `decision` is `rejected`, carrying one of `actor_may_not_request`, `print_running`, `printer_unreachable`, `z_untrusted`, `insufficient_clearance` with the nozzle's Z, the part's height and the margin, `out_of_bounds` with the field, the value and the range, `assertion_required`, `recovery_not_configured` or `printer_cannot`, and `detail` says what would let it go ahead; every refusal is recorded as `recovery_rejected`. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not, or for the printer refusing what was asked. `unreachable` when nothing answers at the configured address.

### bed-clear

Record the operator's word that the bed is clear: nothing is on it that homing Z could crush or a move over the part could strike. Until the next print starts — through printobserver or observed starting at the printer — `recover-home-z` is decided as though it carried `--bed-clear-asserted true`, and `recover-heat`, `recover-park` and `recover-home-xy` as though they carried `--clearance-asserted true`, wherever `[policy.recovery] asserting` counts the operator's word; each one decided on it names it in its `recovery_requested` and `recovery_executed` events as `bed_clear`. Z still has to be trusted for the three moves over the part. The word is read back out of the event log, so it stands across a restart, and only the operator gives it.

Reached at `POST /v1/printer/bed_clear`.

**Arguments.**

- `--actor` — who is asking: `operator`, the one actor whose word is recorded (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** The `bed_clear_asserted` event it recorded, carrying the actor and the reason and no print, and a `detail` sentence saying what it means from now on.

**Failures.** `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not, for the agent's word and for the system's, none of which is recorded. `unreachable` when nothing answers at the configured address.

### hold-setting

Keep one setting of a print as it is, or release it, as the operator. While it is held the agent's request to change it is refused as `held_by_operator`; a pause, a cancel, `restore-chamber`, what a resume puts back and anything the operator asks for are not. Nothing is sent to the printer. It lasts until it is released or the print ends, and stands across a restart of the server. A timed change of the agent's still running on the setting stops being timed: the setting stays where it is, and a release does not start that timer again.

Reached at `POST /v1/prints/{print_id}/hold_setting`.

**Arguments.**

- `--print-id` — the print whose setting is kept (required).
- `--actor` — who is asking: `operator`, the one actor who may (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--setting` — `feedrate`, `flowrate`, `bed_target`, `fan`, `chamber_fan`, or `tool_target:<n>` for one tool's nozzle target (required).
- `--held` — `true` to keep it, `false` to release it (required).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** What was recorded: `setting`, `held`, `reason`, and the `value` it stood at. `value` is `automatic` for chamber fans running on their own, `percent` for a speed, a flow or a fan, or `celsius` for a target: what printobserver holds as standing, or else the target the printer reports. It is absent when neither tells, never a guess, and a change made on the printer's own screen may not be seen.

**Failures.** `rejected` when the server refuses it: the answer's `decision` is `rejected`, carrying `actor_may_not_request` for the agent or `no_active_print` for a print that has ended. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not. `unreachable` when nothing answers at the configured address.

### report-fans

Give printobserver what the chamber's fans were read to do on the printer, as the operator. `OctoPrint` carries no reading of them. The newest report alone is kept, in memory, and adds no event; while it is under 60 seconds old it is the context's `printer_fans` and in the agent's facts, where a fan given power that does not turn is named, and after that it is absent. Nothing is sent to the printer.

Reached at `POST /v1/printer/fans`.

**Arguments.**

- `--actor` — who is asking: `operator`, the one actor who may (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--read-at` — when the fans were read, in UTC (required). Refused when it is over 60 seconds old or in the future.
- `--chamber-1-percent` — the first visible fan's power, 0 to 100 (optional).
- `--chamber-1-rpm` — the first visible fan's speed, 0 or more (optional).
- `--chamber-2-percent` — the second visible fan's power, 0 to 100 (optional).
- `--chamber-2-rpm` — the second visible fan's speed, 0 or more (optional).
- `--filtration-percent` — the filtration fan's power, 0 to 100 (optional).
- `--filtration-rpm` — the filtration fan's speed, 0 or more (optional).

At least one fan is needed, and a fan's power and speed come together.

**Output.** The report as it is kept, under the same names.

**Failures.** `refused` for a report with no fan, half of one, a value out of range or a `--read-at` that is too old or in the future, for an `--actor` the credential is not, and for the agent. `unreachable` when nothing answers at the configured address.

### recheck-camera

Judge a print's camera again, at once, on a fresh frame: the view against the correction in force, and the first-layer alignment — a verdict an earlier frame latched included — taking the correction afresh when the first layer is clearly found on it. Nothing is sent to the printer. While the printer reports the print paused, its bed stands off the plan's height, so only the view is judged. Every judgement is recorded in the print's history as a check's are, naming the fresh frame by its SHA-256. A turn handed an image may not run it, as it may not run `look`.

Reached at `POST /v1/prints/{print_id}/camera/recheck`.

**Arguments.**

- `--print-id` — the print whose camera is judged (required).
- `--actor` — who is asking (required).
- `--actor-file` — the path of a file carrying that value instead (optional).
- `--reason` — why this change is being made, in the actor's own words (required).

**Output.** `frame_path`, the absolute path on the server's own host where the fresh frame was stored; `alignment`, the print's first-layer alignment once judged; `view_correction`, the correction in force once judged, or `null`; and `image_kind` and `image_fallback`, which image a check of the print would be shown of that frame and why. With no calibration configured nothing can be judged: the frame is kept as a look's is, and answered as the whole frame for that reason.

**Failures.** `image-elsewhere` when the frame's path names no file on the host this command ran on: the rest of the answer is printed and the path is replaced by a line saying why. `usage` when the reason is empty, before any request is made. `refused` for an `--actor` the credential is not, when no camera is configured, and when the camera gives no good frame. `unreachable` when nothing answers at the configured address.

### check-camera

Check, on the empty build sheet before a print, that the camera is still aligned with its calibration: one fresh look, judged against the calibration at the bed height given. The calibration's landmarks say whether the camera moved; the sheet's outline, searched for within 10 px of where the calibration draws it, says whether the projection and that height still put the sheet in place, and the translation fitted to it is the correction a print started under the check is drawn through. Nothing is sent to the printer, no agent turn is started and no print is changed. The operator's: a turn's credential reaches its own print alone.

Reached at `GET /v1/camera/check`.

**Arguments.**

- `--sheet` — the sheet on the bed: `smooth-pei` or `textured-pei` (required).
- `--bed-z-mm` — the bed's height in millimetres as the printer read it back with `M114` while idle (required). The fit cannot find it: the sheet's outline moves only 2 to 4 px per millimetre, so a wrong height is caught only when it is about 10 mm off.

**Output.** A `CameraCheck`: its `id`, which a start's manifest names as its `camera_check`; `verdict` — `aligned`, `not_aligned` or `unavailable`; `unavailable_reason` for `unavailable` — `no_frame`, `look_failed`, `frame_mismatch` or `no_calibration`, the camera's or the server's, or `unjudgeable`, the fit's, with its `unjudgeable_cause`: `too_little_sheet_in_view`, `no_sheet_found`, `sheet_occluded`, `landmarks_hidden` or `fit_inconsistent`; `offset_px` and `residual_px`, the fitted translation's length and how far the sheet's edges lie from it, beside `offset_limit_px` (10) and `residual_limit_px` (5); `landmarks_moved`, how many landmarks lie beyond the calibration's drift tolerance; `correction`, for `aligned` alone; the `bed_z_mm` given; `frame`, the stored frame; `image_path`, the absolute path on the server's own host of the frame with the fitted outline and the landmarks drawn; and `message`, what was found and what to do next. Two or more landmarks moved answer `not_aligned` and send the operator to a calibration run whether or not the sheet could be fitted; `unavailable` never does. Every check is recorded as a `camera_checked` event of the printer's, which `printer-history --kinds camera_checked` reads back.

**Failures.** `image-elsewhere` when the drawn frame's path names no file on the host this command ran on: the rest of the answer is printed and the path is replaced by a line saying why. `refused` for a sheet this server carries no outline of, a bed height that is not a number at or above zero, and a server with no camera configured, none of which is recorded. `unreachable` when nothing answers at the configured address.

### check-harness

Whether the supervising agent's harness can run a turn right now, exactly as the server runs one: as the server's own user, with the sign-in `sign-in` keeps under the state directory — not whatever sign-in the caller's own shell holds. The server runs the harness's own status command there and reads only whether it is signed in, then, unless it says it is not, one minimal turn through the same port supervision uses: a fixed one-line prompt, in no session, bounded by `supervisor.check_turn_timeout_s` (120 seconds by default), answered only when the reply carries the expected words. A lapsed sign-in can report signed in and still fail that turn. Nothing is sent to the printer and nothing is recorded. It is the operator's: a supervision turn's credential is refused it. A client's preflight runs it before starting a print, so a print nothing would supervise is not started.

Reached at `GET /v1/harness/check`.

**Arguments.** None of its own; the four global options are the whole of it.

**Output.** `ready`, true only when `signed_in` is not `no` and `turn` is `answered`; `harness`, the configured harness; `signed_in` — `yes`, `no`, or `unknown` for a harness with no status command this program knows; `turn` — `answered`, `failed`, or `not_tried` when the harness says it is not signed in; `reason`, one sentence saying why it is not ready, and `next_step`, either `printobserver sign-in` when a sign-in would fix it or a sentence saying what to check and to run `printobserver check-harness` again — both `null` when it is ready. A harness that cannot run is this answer, under `success`; nothing the harness prints, and nothing of its credentials, is in it.

**Failures.** `refused` when the supervisor answers something this program will not act on; `unreachable` when nothing answers at the configured address.

### check-detector

Whether the failure detector's record is being read, asked with no print running. The printer is the one `[obico] printer_id` names, else the one Obico's webhook last named, else the one printer Obico lists — archived ones left out; with none or several, none is guessed. Its record is read for this answer. Nothing is sent to the printer and nothing is recorded. A client's preflight runs it before starting a print, so a print the detector would never score is fixed before it starts.

Reached at `GET /v1/detector/check`.

**Arguments.** None of its own; the four global options are the whole of it.

**Output.** `ready`, true only when a printer is known and its record was read just now; `printer_id`, Obico's id for it, `null` when none is known; `printer_source` — `configured`, `webhook`, `found` or `none`; `reason`, one sentence saying why it is not ready — with several printers, how many, each id and name, and the setting — and `next_step`, what to do; both `null` when it is ready. A detector that is not read is this answer, under `success`.

**Failures.** `refused` when the supervisor answers something this program will not act on; `unreachable` when nothing answers at the configured address.

### check-resume

Whether an open print is ready to resume, and what a resume puts back once it moves. Nothing is sent to the printer and nothing is recorded. It answers the same way for a print the printer stopped itself and for an ordinary pause, after the refusals a printer stop makes: a stop held at the printer's screen answers `continue_at_printer`, and `OctoPrint` still pausing or resuming answers `wait`. Otherwise the nozzle decides. A hot chamber is named, and never holds a resume back.

Reached at `GET /v1/prints/{print_id}/check_resume`.

**Arguments.**

- `--print-id` — the print this command is about (required).

**Output.** `ready`; `next_step` — `resume`, `continue_at_printer`, `wait` or `warm_nozzle_first`; `message`, the same in plain words, starting with clearing the heater message on the printer's screen whenever the nozzle heater is off; `paused_s`, `stopped_by` and `held_by`; `reasons`; `nozzle` and `chamber`, each with its actual, its target and whether it is `ready`, the nozzle also with `heater_off` and `reheats_itself`; `will_restore`, each item a resume puts back once the print moves, with its `setting`, `value`, `source` and any `note`; and `look_for`, what to check on the part after a long stop.

**Failures.** `refused` when the print has ended, does not exist, or the credential is not the operator's or the print's own turn's; `unreachable` when nothing answers at the configured address.

### watch

Follows what the supervisor records as one stream, filtered by the supervisor rather than by the caller, until the watched print ends, a signal stops it, the supervisor cannot be reached, or the supervisor refuses it. It asks `events` again from its own cursor for as long as it runs, so a consumer runs no polling loop of its own.

Composes `GET /v1/events`.

**Arguments.**

- `--print-id` — follow that print's events and every event belonging to no print, replayed from the print's first event, and end when the print ends (optional; without it, every event from now on, and the stream ends only by a signal or a failure).
- `--after` — start after this event rather than where `--print-id` or now would (optional).
- `--kind` — one kind to pass; give it again for another (optional, repeatable).
- `--exclude-kind` — one kind never to pass; give it again for another (optional, repeatable).
- `--sample` — `KIND=SECONDS`: pass the first event of that kind and then at most one per that many seconds by `received_at`, dropping the rest — `--sample periodic_observation=300` keeps one routine observation every five minutes (optional, repeatable).
- `--heartbeat-s` — with nothing else to print for that many seconds, print a heartbeat (optional; 0, the default, prints none).
- `--reconnect-s` — how long to keep retrying from the cursor while the supervisor cannot be reached (optional; 30 by default).

**Output.** With `--json`, every line is one JSON object: each passing event exactly as `history --json` prints it; `{"watch_heartbeat": {"at": "<timestamp>", "since": "<timestamp>", "cursor": "<event id>" | null}}` each `--heartbeat-s` seconds with nothing else to print, `since` being when the last line was printed or the stream started; and always, as the last line, `{"watch_ended": {"reason": "print_ended" | "interrupted" | "unreachable" | "refused", "detail": "<text>", "cursor": "<event id>" | null}}`. Watching a print, every passing event stored before its end is printed before the ending, and no event the filters exclude is printed — the `print_ended` event included, which is printed only when the filters pass it. A watch started or reconnected after the print ended replays what is left and then ends. Without `--json`, one line per event and the same ending in words, on standard error for `unreachable` and `refused`; that rendering is not a contract.

**Failures.** Each is its own ending line and exit: `print_ended` and `interrupted` (SIGINT or SIGTERM) exit `success`; `unreachable` once the supervisor has not answered for longer than `--reconnect-s`; `refused`, at once and never retried, when the supervisor refuses the credential or the request — a malformed `--kind` among them. A malformed `--sample`, or a number of seconds below zero — the only bound either takes — is refused with `usage`, and a configuration this program cannot read with `unconfigured`, before any stream starts and without an ending line.
