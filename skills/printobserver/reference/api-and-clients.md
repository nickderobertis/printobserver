# The API and the clients

The HTTP surface `printobserver server` serves, and the clients this repository
publishes for it. This document covers the one versioned prefix, how a request is
authenticated, the operations — one entry each — and the clients, one entry per
method each of them exports.

## The one versioned prefix

Every public operation is served beneath `/v1`, takes `application/json` where it
takes a body at all, and answers `application/json`.

One endpoint sits outside it: `/obico/webhook`, where Obico's own webhook
notification plugin posts. That is the producer's ingress rather than an
operation a client calls — it is authenticated by its shared secret alone rather
than by the API credential or an actor, it carries Obico's body rather than this
system's, and it answers before its handling completes so that the producer's
short posting timeout is never the thing that loses an alert. The API credential
does not admit a post there, and the shared secret does not admit a versioned
operation.

## How a request is authenticated

Every request to a versioned operation carries a credential, as
`Authorization: Bearer <credential>`. A request with no such header, a malformed
one or a credential nobody holds is answered `401` before anything reads it —
with the error body, under the operations' own media type, and a
`WWW-Authenticate: Bearer` header — so it reaches no store, no printer and no
record. Nothing turns this off. Two kinds of credential are admitted, and each
is one identity.

**The operator's.** The server keeps only its verifier — `sha256:` and the
SHA-256 of the credential's UTF-8 bytes, in lowercase hexadecimal — from
`api.credential_verifier`, or else `api-credential.verifier` in its state
directory, and compares a presented credential's digest to it in constant time.
`printobserver credential issue` draws the operator a credential from 32 bytes of
the operating system's secure random source, writes it into their own client
configuration and prints the verifier line; `printobserver credential verifier`
prints the verifier of one handed to it on standard input. With no verifier
anywhere, every operator request is refused `401` naming `printobserver
credential issue`. A plaintext `api.credential`, which earlier versions read, is
still admitted until it is replaced, and the server warns on every start that it
is there; with both keys, the verifier wins. The server writes no operator
credential anywhere: a legacy `api-credential` it generated is converted into
the verifier file and deleted on the first start, and a legacy `client.toml` is
deleted at every start.

**A supervision turn's.** Each turn is minted a credential of its own when it
starts — 32 bytes of the same random source — bound to the agent, that turn's
session and that turn's print, held in the server's memory alone, and revoked
when the turn ends, however it ends, and when the server restarts. It reaches
the turn through the harness's environment alone, as `PRINTOBSERVER_SERVER` and
`PRINTOBSERVER_CREDENTIAL`; no file holds it.

**Who is asking is who authenticated.** Every mutating operation carries an
actor in its body, and the body's actor is held to the credential before the
policy is asked anything: the operator's credential acts as `operator` only, a
turn's acts as `{"agent": {"session_name": …}}` for its own session only, and no
credential acts as `system`, whose actions are the server's own. A turn's
credential reaches the operations about its own print — and an image of it —
`prints`, and the four reads of the spool ledger, which are the printer's rather
than any one print's, and is refused `start_print` and `manifest_set`. A spool
command names no print, so a turn's print binding constrains none of them: what
refuses one is the envelope's grants, which give the agent none by default. Every refusal
here is `403`, naming the identity that authenticated and what the request
claimed or named, and nothing is decided or recorded. So the agent's minimum
interval holds every machine-changing action a turn asks for, whatever actor it
claims.

A client reads the credential and the server's address from a configuration file
or from `PRINTOBSERVER_SERVER` and `PRINTOBSERVER_CREDENTIAL`; neither is ever a
request parameter. The command-line program reads the operator's own
`printobserver/client.toml` under their configuration home first, then the
server's own file, unless `--config` names one, and the two variables win; with
both set and no `--config` it reads no file. Refused `401`, it exits
`unconfigured` and says where the credential is read from; refused `403`, it
exits `refused` with the server's words. Each client raises the error it raises
for any other unsuccessful answer, carrying the status.

A mutating operation answers `200` when it was carried out and `409` when the
policy refused it. A rejection is not a transport failure — the body is the same
action record, carrying the rejection's own reason, the value asked for and the
range allowed. A spool command's answer is `SpoolCommandAnswer` either way, and
carries its `decision` at the top rather than in a record: `actor_may_not_request`
when the grants refuse it and `spool_refused`, with a tagged `cause` and a
`message`, when the ledger cannot carry it out.

## The operations

### prints

Every print the server holds, ended or not, most recently opened first, and which
of them the printer's current job belongs to.

`GET /v1/prints` — answers success.

Takes nothing. It answers `PrintsAnswer`: `prints`, each a `PrintRecord`, and
`active`, the print ID of the printer's current job. `active` is present exactly
when the printer reports a job in one of the active states — `printing` and
`paused`, of the `PrinterState` vocabulary — and absent when the printer reports
any other state or cannot be read, in which case the stored prints are still the
answer.

Reading it **adopts** that job: when no print with no end recorded is that job,
the server opens one — carrying the job's file name and no Obico ID — and names it
`active`; otherwise the most recently opened such print is `active`. Reading it
again while the same job runs opens nothing further, and it asks the printer for
its job and for nothing else. An open print's recorded `state` is `printing`
whether or not the printer is paused now; the printer's live state is `status`'s
answer.

**Which open print a running job is.** OctoPrint names a job by its file alone,
so an open print of the job's file is that job unless the running times tell them
apart. OctoPrint's `printTime` counts a pause while it lasts and takes it back out
at the resume, so the time a job has spent printing only grows. A print records
`job_print_time_s`, the longest running time a read found its job printing at, and
`job_started_at`, the read's instant less the running time it reported, which a
resume moves later. A job of the same file reporting more than 120 seconds (the
identity tolerance) less than `job_print_time_s` is a later job: the open print is ended with
`a later job of the same file replaced it`, and the job is given a print of its
own. No pause, read or not, splits a print. Where either side has no running time —
a print recorded before these fields, or opened by an alert or a start before any
read found its job printing, or a printer reporting none — the file name decides.

**When a print ends.** At any read of the printer's job — this listing, `status`,
`context`, a supervision turn, a start, and the server's own start — that finds
the job no longer printing or paused: its interventions are expired, it is ended
with `the print reached <state>`, and its session is closed. A printer that cannot
be read, or reports a state the vocabulary does not name, ends nothing. A read
made while a supervision turn holds the print leaves it to that turn, and a turn
finding its print already ended runs nothing.

**What cannot be told apart, and is kept as one print.** A later job of the same
file that, when a read first finds it, has printed for no less than the earlier
job was last seen printing, less 120 seconds (the identity tolerance); and a later job replacing one no
read ever found printing. A pause between two reads looks exactly like either.

The first Obico alert or printer notification about that job attaches its Obico
print ID to the adopted print rather than opening a second: a print already
carrying the alert's ID is that print; otherwise the most recently opened print
with no end recorded, no Obico ID, the alert's own file name and a
`job_started_at` no more than 120 seconds (the identity tolerance) before the alert's `print.started_at` —
earlier is no objection, since a resume moves `job_started_at` later — takes the
ID; otherwise a print is opened for the alert. The file name is the key, because
Obico's `print.filename` is the name OctoPrint reports as the job's file. An alert
reads no printer, so it ends nothing; the next read that finds the later job ends
the earlier print.

### status

What the print and the machine are doing right now.

`GET /v1/prints/{print_id}/status` — answers success.

Takes `print_id` (path). Its `detector` — and the context's — is one of five
statuses, evidence that the detector is scoring the print coming first:
`scoring_nothing_flagged` and `scoring_flagged`, read from Obico's own record of
the printer moving between two of the server's reads within two observation
intervals, the second once an Obico failure alert has arrived for the print;
then `available` and `unavailable`, from the detector's health check; and
`unchecked`, with no evidence of any kind. A scoring status carries a failing
health check as `probe_failure`; any other carries why Obico's record is not
being read as `scoring_unread`. The two scoring statuses and both fields are
new, so a client that knew only the three health statuses reads it afresh.

### context

Everything one supervision turn is given about a print, in one read, with the latest image already materialized to a path.

`GET /v1/prints/{print_id}/context` — answers success.

Takes `print_id` (path).

Its answer carries `image_path`, an absolute path on the server's
own filesystem. No route of this server answers image bytes.

### image

One image record and the absolute path its bytes are at.

`GET /v1/images/{image_id}` — answers success.

Takes `image_id` (path).

Its answer carries `path`, an absolute path on the server's
own filesystem. No route of this server answers image bytes.

### history

The print's events, newest first.

`GET /v1/prints/{print_id}/history` — answers success.

Takes `print_id` (path), `limit` (query, optional).

### events

The event log after a cursor, oldest first in the order it was stored, waiting
up to `wait_s` seconds for an event to pass. A read: it takes no actor. The
`watch` command follows it as one stream.

`GET /v1/events` — answers success.

Takes `after` (query, optional), `print_id` (query, optional), `kinds` (query,
optional, repeatable), `exclude_kinds` (query, optional, repeatable), `wait_s`
(query, optional), `limit` (query, optional).

- `after` is an event id; only events stored after it are answered. With no
  `after`, the read starts after the newest event stored at the request — or,
  with `print_id`, at that print's first event, so a print is replayed and then
  followed.
- `print_id` scopes the read to that print's events and every event that
  belongs to no print. Without it every event is in scope.
- `kinds` passes only those kinds; `exclude_kinds` never passes them. Each must
  match `^[a-z][a-z0-9_]*$` or the request is refused `400`; a well-formed kind
  nothing declares is taken.
- `wait_s` is 0 to 60, default 0: with nothing passing after the cursor, the read
  waits up to that long and answers the moment a passing event is stored.
- `limit` is 1 to 500, default 100. A value out of range is refused `400`
  naming it.

It answers `EventsAnswer`: `events`, each an `EventRecord` exactly as `history`
serves it; `cursor`, the last event the read examined whether or not it passed,
to give as `after` next, or `null` when there was nothing to start after; and,
with `print_id` only, `print_ended` — the print's end as stored, an object of
its `print_ended` event's `event_id`, `received_at` and `outcome`, reported
whatever `kinds` and `exclude_kinds` say, and `null` while the print is open.

### look

A fresh look at the print: waits up to `wait_s` seconds — at most 90, and a
longer wait is refused — for an event to arrive for the print's running turn,
returning the moment one does, then writes the look into the print's history,
takes a frame from the configured camera and reads the printer as it is now.

`GET /v1/prints/{print_id}/look` — answers success.

Takes `print_id` (path), `wait_s` (query, optional).

With no print named, a look is the printer's — before a print, between prints,
after one, the bed check before a start among them. It waits `wait_s` seconds —
at most 90, and a longer wait is refused — on nothing any print's agent is owed,
then takes a frame from the configured camera, writes the look and the frame
together into the printer's own history, belonging to no print, and reads the
printer as it is now; it never answers anything under `arrived`. A supervision
turn's credential is refused it `403`, and so is a read through `image` of a
frame it kept: what belongs to no print is the operator's. The server serves it
as an operation of its own, `printer_look`, and the command-line program reaches
it as `look` with no `--print-id`.

`GET /v1/look` — answers success.

Takes `wait_s` (query, optional).

### manifest_get

The manifest a print is running under, and every range it asked wider than the envelope allows.

`GET /v1/prints/{print_id}/manifest` — answers success.

Takes `print_id` (path).

### manifest_set

Replace that manifest. It carries a reason, because a manifest narrows what any actor may ask for.

`PUT /v1/prints/{print_id}/manifest` — answers success.

Takes `print_id` (path), `reason` (body), `manifest` (body).

### spools

Every spool, the retired ones only when asked for, and the charges a tool holds after a filament change nobody confirmed.

`GET /v1/spools` — answers success.

Takes `include_retired` (query, optional). It answers `SpoolsAnswer`:
`at_a_glance`, one line per spool in the order `spools` lists them, composed by
the server — name, material, remaining and initial grams to one decimal, the
tool it is on or `not loaded`, `verified` or its oldest mark's reason with how
many more it holds, and `retired` on a retired spool's line; `spools`, each a
`SpoolRecord`, most recently registered first; and `pending`, each a
`PendingCharge`, oldest first.

### spool

One spool, retired or not, and the newest twenty timeline events naming it.

`GET /v1/spools/{spool_id}` — answers success.

Takes `spool_id` (path). It answers `SpoolAnswer`: `spool` and `recent`. A spool
nothing holds is answered `404`.

### printer_history

The printer timeline: the event log's printer-wide kinds, across every print, newest first.

`GET /v1/history` — answers success.

Takes `kinds` (query, optional, repeatable — `kinds=print_started&kinds=filament_consumed`), `since` (query, optional), `until` (query, optional), `spool_id` (query, optional), `before` (query, optional), `limit` (query, optional). It answers `TimelineAnswer`: `events`, and `next`, the event to give as `before` for the following, older page, absent on the last. `limit` is 100 when left out and refused above 1,000; a kind outside the timeline is refused `400`.

### preflight

Whether the spools loaded hold enough for one file, by `OctoPrint`'s analysis of it, read now.

`GET /v1/preflight` — answers success.

Takes `file_name` (query) and `sheet` (query, optional). It answers
`PreflightAnswer`: `preflight`, a `Preflight` — each tool's spool, figures,
marks and verdict, and the worst verdict; the `material` result for tool 0; and
the `sheet` result when `sheet` was given. It records nothing and waits for no
analysis.

### pause

Pause the print.

`POST /v1/prints/{print_id}/actions/pause` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `reason` (body).

### resume

Resume the print.

`POST /v1/prints/{print_id}/actions/resume` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `reason` (body), `user_approved` (body, optional).
`user_approved` says a person approved the resume. A client resuming during a
printer stop that `OctoPrint` holds has to send it as `true`.

### cancel

Cancel the print.

`POST /v1/prints/{print_id}/actions/cancel` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `reason` (body).

### start_print

Start a print of a named file, bounded by a manifest.

`POST /v1/prints/{print_id}/actions/start_print` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `file_name` (body), `manifest` (body), `override_filament_check` (body, optional), `override_material_check` (body, optional), `override_sheet_check` (body, optional), `reason` (body).

The manifest's `sheet` names the build sheet the print goes down on, one of the
ids the server's sheet table names; a start whose manifest names none is refused
`sheet_not_declared`,
and no override lets it through. A start the policy accepted is held to the
filament, material and sheet checks before the printer is asked anything, and a
refusal turns into `insufficient_filament`, `unverified_spool`,
`analysis_unavailable`, `material_refused` or `sheet_refused`, each carrying
what it compared. `override_filament_check`, `override_material_check` and
`override_sheet_check` set `true` by the operator each let their own check's
refusal go ahead, recorded as overridden.

The manifest's optional `camera_check` names a `check_camera` made before the
print: a start naming one is refused `camera_check_refused`, its `objection`
`unknown`, `not_aligned` or `other_sheet`, unless that check found the camera
`aligned` on the manifest's `sheet`, and no override lets it through. The print's
`print_started` carries it, and every check of the print is drawn through its
correction from its first check that names a layer.

A start reads the printer first, ending every open print that read finds over, and
when no print is then open it opens one for the file — so the action, its events
and its manifest belong to the print the answer's `record.print_id` names, which
may not be `print_id`. Act on that print afterwards.

### set_feedrate_factor

Set the feedrate multiplier.

`POST /v1/prints/{print_id}/actions/set_feedrate_factor` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `duration_s` (body, optional), `factor` (body), `reason` (body).

### set_flowrate_factor

Set the flowrate multiplier.

`POST /v1/prints/{print_id}/actions/set_flowrate_factor` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `duration_s` (body, optional), `factor` (body), `reason` (body).

### set_tool_target_c

Set one tool's target temperature.

`POST /v1/prints/{print_id}/actions/set_tool_target_c` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `duration_s` (body, optional), `reason` (body), `target_c` (body), `tool` (body).

### set_bed_target_c

Set the bed's target temperature.

`POST /v1/prints/{print_id}/actions/set_bed_target_c` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `duration_s` (body, optional), `reason` (body), `target_c` (body).

### set_fan_percent

Set the fan percentage.

`POST /v1/prints/{print_id}/actions/set_fan_percent` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `duration_s` (body, optional), `percent` (body), `reason` (body).

### restore_chamber

Send the chamber's standing target and fan mode again.

`POST /v1/prints/{print_id}/actions/restore_chamber` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `reason` (body).

### set_chamber_fan

Hold the chamber's fans at a percentage.

`POST /v1/prints/{print_id}/actions/set_chamber_fan` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `duration_s` (body, optional), `percent` (body), `reason` (body).

### acknowledge_failure

Record what was made of a failure event and what should happen next.

`POST /v1/prints/{print_id}/actions/acknowledge_failure` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `disposition` (body), `event_id` (body), `reason` (body).

### close_print

Close a print record printobserver left open, with the outcome the operator
judges it ended with. It asks nothing of the machine and charges no spool, and
it is the operator's alone: a configuration granting it to the agent is refused
at start.

`POST /v1/prints/{print_id}/actions/close_print` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `outcome` (body), `reason` (body).

### register_spool

Register one spool.

`POST /v1/spools/actions/register_spool` — answers success, rejected.

Takes `actor` (body), `color` (body, optional), `density_g_cm3` (body, optional), `diameter_mm` (body, optional), `initial_g` (body), `material` (body), `name` (body), `reason` (body), `remaining_g` (body, optional), `tare_g` (body, optional). It answers `SpoolCommandAnswer`.

### load_spool

Load a spool onto a tool, swapping out the one there.

`POST /v1/spools/{spool_id}/actions/load_spool` — answers success, rejected.

Takes `spool_id` (path), `actor` (body), `reason` (body), `tool` (body). It answers `SpoolCommandAnswer`.

### unload_spool

Unload a spool from its tool.

`POST /v1/spools/{spool_id}/actions/unload_spool` — answers success, rejected.

Takes `spool_id` (path), `actor` (body), `reason` (body). It answers `SpoolCommandAnswer`.

### adjust_spool

Correct a spool's figure from exactly one of a remaining figure or a scale reading.

`POST /v1/spools/{spool_id}/actions/adjust_spool` — answers success, rejected.

Takes `spool_id` (path), `actor` (body), `gross_g` (body, optional), `reason` (body), `remaining_g` (body, optional). It answers `SpoolCommandAnswer`.

### retire_spool

Retire a spool, after which it takes no further command.

`POST /v1/spools/{spool_id}/actions/retire_spool` — answers success, rejected.

Takes `spool_id` (path), `actor` (body), `reason` (body). It answers `SpoolCommandAnswer`.

Each body is that `SpoolCommand` variant's own fields, less the `command` tag and
— for the four about one spool — the `spool_id` its path carries; a field the
variant does not declare is refused `400`, as is a body naming either of those
two. Every one carries a reason, refused `400` when it is empty before anything
is decided or written.

### recover_status

What every recovery action is checked against now, and what each would meet for the caller.

`GET /v1/printer/recovery` — answers success.

Takes nothing. It answers `RecoveryStatus`: `state`; `z_trust`, `{"trusted_since": <timestamp>}` or `{"untrusted": "<why>"}`; `position`, `{x, y, z}` read only while Z is trusted, else `null`; `temperatures`; `last_print`, `{print_id, tallest_mm, footprint}` read from that print's own G-code up to its last recorded file position, else `null`; `paused_print`, `{print_id, resumable}` while a print is paused, else `null`; `z_home`, `{x, y, sweeps_bed}`; and `actions`, one `{action, allowed}` per action, with `refusal` — a `RecoveryRejection` — exactly when `allowed` is false.

### recover_lift

Move the nozzle away from the bed by `mm`.

`POST /v1/printer/recovery/recover_lift` — answers success, rejected.

Takes `actor` (body), `mm` (body), `reason` (body). It answers `RecoveryAnswer`.

### recover_cool

Set every heater's target to zero.

`POST /v1/printer/recovery/recover_cool` — answers success, rejected.

Takes `actor` (body), `reason` (body). It answers `RecoveryAnswer`.

### recover_fan

Set the part-cooling fan, from 0 to 100 percent.

`POST /v1/printer/recovery/recover_fan` — answers success, rejected.

Takes `actor` (body), `percent` (body), `reason` (body). It answers `RecoveryAnswer`.

### recover_heat

Heat one tool, within the safety envelope's range for it.

`POST /v1/printer/recovery/recover_heat` — answers success, rejected.

Takes `actor` (body), `clearance_asserted` (body, optional), `reason` (body), `target_c` (body), `tool` (body). It answers `RecoveryAnswer`.

### recover_park

Move the head to the configured `recovery.park_xy`.

`POST /v1/printer/recovery/recover_park` — answers success, rejected.

Takes `actor` (body), `clearance_asserted` (body, optional), `reason` (body). It answers `RecoveryAnswer`.

### recover_home_xy

Home X and Y.

`POST /v1/printer/recovery/recover_home_xy` — answers success, rejected.

Takes `actor` (body), `clearance_asserted` (body, optional), `reason` (body). It answers `RecoveryAnswer`.

### recover_home_z

Home Z. Needs `bed_clear_asserted` true from the operator, and is never the agent's.

`POST /v1/printer/recovery/recover_home_z` — answers success, rejected.

Takes `actor` (body), `bed_clear_asserted` (body, optional), `reason` (body). It answers `RecoveryAnswer`.

Recovery moves the printer, not a print, and accepts no G-code. Every action is
refused `print_running` while a print is printing or cancelling and
`printer_unreachable` while the printer is offline; lift, cool and fan need
nothing more; heat, park and home XY need Z trusted — from a Z home or a print
printobserver started, lost on a disconnect, an error, a reset, an
`interrupted` or `failed` ending, a Z home or a lift the printer failed, or a
restart — and the nozzle
`recovery.clearance_margin_mm` above the last print's tallest part, or the
operator's `clearance_asserted`. A Z home needs the operator's
`bed_clear_asserted`. The operator's word that the bed is clear, recorded by
`bed_clear`, stands in for both until the next `print_started`, wherever
`[policy.recovery] asserting` counts the operator's word, and a request decided
on it names that event as `bed_clear` in its `recovery_requested` and
`recovery_executed`. The agent's assertion never counts, and the
agent holds no recovery unless `[policy.recovery]` grants one. Any recovery
executed while a print is paused makes that print's `resume` refused
`print_not_resumable`, naming the `recovery_executed` event. A refusal is a
`RecoveryRejection` — `actor_may_not_request`, `print_running`,
`printer_unreachable`, `z_untrusted`, `insufficient_clearance`,
`out_of_bounds`, `assertion_required`, `recovery_not_configured` or
`printer_cannot` — answered `409` as the answer's `decision.rejected`, with `detail` saying what
would let it go ahead. Each request writes `recovery_requested` and then
`recovery_executed` or `recovery_rejected`, with no print. A body carrying a
field no action declares, raw G-code included, or no reason, is refused `400`
and recorded nowhere.

### bed_clear

The operator's word that the bed is clear, recorded once and honoured by every recovery that needs the bed or the nozzle clear until the next print starts.

`POST /v1/printer/bed_clear` — answers success.

Takes `actor` (body), `reason` (body). It answers `BedClearAnswer`: the `bed_clear_asserted` event, with no print, and a `detail` sentence. The one actor admitted is `operator`: the agent's own word, a turn claiming the operator and any claim to the system are refused `403`, and a reason that is absent or blank `400`, each recorded nowhere. The word is read back out of the event log, so it stands across a restart.

### hold_setting

One setting of a print kept as it is, or released, by the operator. While it is held the agent may not change it. Nothing is sent to the printer.

`POST /v1/prints/{print_id}/hold_setting` — answers success, rejected.

Takes `print_id` (path), `actor` (body), `setting` (body), `held` (body), `reason` (body). `setting` is an `Adjustable`: `feedrate`, `flowrate`, `bed_target`, `fan`, `chamber_fan` or `tool_target:<n>`. It answers `SettingHeldPayload` — `setting`, `held`, `reason` and an optional `value` — which is also the `setting_held` event in the print's history. `value` is `automatic` for chamber fans running on their own, `percent` for a speed, a flow or a fan, or `celsius` for a target: what printobserver holds as standing, or else the target the printer reports. It is absent when neither tells, never a guess, and a change made on the printer's own screen may not be seen. The context lists what is held as `held_settings`, each a `setting` and that `value`, which follows a later change printobserver knows of and after a restart is at least what the event recorded. The hold lasts until it is released or the print ends, and stands across a restart. While it stands the agent's request to change the setting is refused `409` as `held_by_operator`, naming the `adjustable`. A refusal is `HoldRefusedAnswer`, `409`, whose `decision` is `actor_may_not_request` for the agent and `no_active_print` for a print that has ended; a reason that is absent or blank is refused `400`, and a claim to an actor the credential is not `403`.

### report_fans

What the chamber's fans were read to do, handed over by whoever read them on the printer: `OctoPrint` carries no reading of them. Nothing is sent to the printer and no event is recorded.

`POST /v1/printer/fans` — answers success.

Takes `actor` (body), `read_at` (body), `chamber_1_percent` (body), `chamber_1_rpm` (body), `chamber_2_percent` (body), `chamber_2_rpm` (body), `filtration_percent` (body), `filtration_rpm` (body). `chamber_1` and `chamber_2` are the visible chamber fans and `filtration` the filtration fan; a `_percent` is a fan's power, 0 to 100, and an `_rpm` its speed, 0 or more. Each fan is optional, at least one is needed, and a fan's two fields come together. It answers `PrinterFans`, the report as it is kept: the newest alone, in memory. While it is under 60 seconds old it is the context's `printer_fans`, and after that it is absent. A report that is empty, half-given, out of range, over 60 seconds old or in the future is refused `400`; the agent's, and a claim to an actor the credential is not, `403`.

### recheck_camera

A print's camera judged again on a fresh frame: its view, and its first-layer alignment, a latched verdict included, taking the correction afresh when the first layer is clearly found. Nothing is sent to the printer.

`POST /v1/prints/{print_id}/camera/recheck` — answers success.

Takes `print_id` (path), `actor` (body), `reason` (body). It answers `RecheckCameraAnswer`: `frame_path`, the fresh frame's absolute path on the server's own host; `alignment`, the print's `PrintAlignment` once judged; `view_correction`, the `ViewCorrection` in force, or `null`; and `image_kind` and `image_fallback`, which image a check would be shown of that frame and why. Each judgement is recorded in the print's history as `first_layer_alignment_judged`, `camera_view_judged` and, when a pass put a correction in force while the landmarks had moved, `camera_view_refit`, each naming the frame by `frame_sha256`. While the printer reports the print paused, only the view is judged. With no calibration configured nothing can be judged: the frame is kept as a look's `camera_look` is, and answered as the whole frame with `no_calibration`. A server with no camera configured, and a camera giving no good frame, are refused `503` in the server's own error shape, carrying no record because nothing was decided; a reason that is absent or blank `400`, and a claim to an actor the credential is not `403`. A turn handed an image is not allowed it.

### check_camera

The camera's alignment with its calibration checked on the empty sheet before a print, from one fresh look. Nothing is sent to the printer.

`GET /v1/camera/check` — answers success.

Takes `sheet` (query), `bed_z_mm` (query). It answers `CameraCheck`: `aligned` with the `ViewCorrection` a print started under it is drawn through, `not_aligned` when two or more landmarks lie beyond the calibration's drift tolerance or the sheet lies more than 10 px from where the calibration draws it, or `unavailable` with its `unavailable_reason` — and, for `unjudgeable`, its `unjudgeable_cause` — beside the offset, the residual, the frame, the drawn frame's absolute path on the server's own host and a `message`. `bed_z_mm` is the bed's height as `M114` read it back while idle. Each check is recorded as a `camera_checked` event belonging to no print, in the printer timeline, carrying the answer. A sheet the server carries no outline of, and a height that is not a number at or above zero, are refused `400`; a server with no camera configured `503`, recording nothing; a turn's credential `403`.

### check_harness

Whether the supervising agent's harness can run a turn right now, exactly as the server runs one. Nothing is sent to the printer and nothing is recorded.

`GET /v1/harness/check` — answers success.

Takes nothing. It answers `HarnessReadiness`: `ready`, true only when `signed_in` is not `no` and `turn` is `answered`; `harness`, the configured `supervisor.harness`; `signed_in`, `yes`, `no` or `unknown` — what the harness's own status command says, run as the server's user with the harness's sign-in directory under the state directory, and `unknown` for a harness with no status command this program knows; `turn`, `answered`, `failed` or `not_tried` — one minimal turn through the port supervision uses, in no session, bounded by `supervisor.check_turn_timeout_s`, answered only when the reply carries the expected words, and not tried when the harness says it is not signed in; `reason`, one sentence, and `next_step`, `printobserver sign-in` when a sign-in would fix it and a sentence otherwise — both `null` when it is ready. Every field is always present. A harness that cannot run is this answer rather than an error, and nothing the harness printed is in it. A supervision turn's credential is refused `403`.

### check_detector

Whether the failure detector's record is being read: the Obico printer found when none is named, and its record read for this answer. Needs no print; nothing is sent to the printer and nothing is recorded.

`GET /v1/detector/check` — answers success.

Takes nothing. It answers `DetectorReadiness`: `ready`, true only when a printer is known and its record was read just now; `printer_id`, Obico's id for that printer, `null` when none is known; `printer_source` — `configured` (`[obico] printer_id`), `webhook` (named by Obico's last post), `found` (the one printer Obico lists, archived ones left out) or `none`; `reason` and `next_step`, both `null` when it is ready. With none or several printers in Obico none is guessed: the reason gives the count, each id and name, and the setting to write. Every field is always present, and a detector that is not read is this answer rather than an error. A supervision turn's credential is refused `403`.

### check_resume

Whether an open print is ready to resume, and what a resume puts back once the print moves. Nothing is sent to the printer and nothing is recorded.

`GET /v1/prints/{print_id}/check_resume` — answers success.

Takes `print_id` (path). It answers `ResumeCheck`: `ready`, and `next_step` — `resume`, `continue_at_printer` while the printer's own screen holds a stop, `wait` while `OctoPrint` is pausing or resuming or the print is not paused, or `warm_nozzle_first` — with `message` saying it in plain words; `paused_s`, how long the print has stood still; `stopped_by` — `agent`, `operator`, `printobserver`, `failure_detector`, `printer` or `outside`; `held_by` — `printer_screen`, `octoprint` or `firmware`; `reasons`, each finding; `nozzle` — `actual_c`, `target_c` (the lower of the target held when the print stopped and the one to be put back; the 0 C of a heater that has since gone off is never it), `ready` (no more than 5 °C below that target), `heater_off` and `reheats_itself`; `chamber` — `actual_c`, `target_c` (the standing target, one `OctoPrint` dropped included) and `ready` (no more than 4 °C over it; a chamber with no reading in the last minute does not block); `will_restore`, the items a resume puts back in the order they are sent; and `look_for`, what to check on the part after a stop of 10 minutes or more. `paused_s`, `stopped_by` and `held_by` are `null` when the print is not stopped. A print that has ended is refused `409`, and one that does not exist `404`.

## The clients

One entry per client this repository declares, and one entry per method that
client exports. The set is read off `repo-policy.toml`'s `crates.clients`, so a
client added or removed moves what this section owes with it.

### printobserver-sdk

The Rust client is typed and blocking. Its request and response types and its
operation methods are generated from the committed schemas. It carries its own
HTTP transport and depends on neither the core nor the server. Construct a
`Client` with an address and an `Actor`; the actor accompanies every action.

Every generated mutating method requires a reason and refuses an empty or
whitespace-only reason before sending a request. Adjustment methods also take
`duration_s: Option<i64>`. A policy refusal returns `ClientError::Rejected`
carrying a `Rejection` with `reason`, `requested`, `allowed`, and the complete
answer as a `RejectedAnswer`: `Action`, an action's answer, or `SpoolCommand`, a
spool command's. The Python and Node clients carry the same refusal as the
union of the two answers. Image answers preserve absolute paths on the server's host.

The Python distribution `printobserver-sdk` and npm distribution
`@printobserver/sdk`, implemented at `python/printobserver-sdk` and
`npm/printobserver-sdk`, expose the same generated operation names and response
shapes. The `printobserver-cli` registry distributions carry the command-line
program; they are separate from these client libraries.

Each client exports `CONTRACT_VERSION`, the server contract version it was
generated against. A published crate, wheel or npm package reports the release
version it was built at, which the wheel's `printobserver-contract-version`
metadata and the npm manifest's `printobserverContractVersion` field also
record. A client run or compiled from a checkout reports that checkout's
workspace version. A Python or Node client used from a checkout reads that
version from the workspace's `Cargo.toml` when imported, and refuses to import,
naming the manifest, when it cannot find that file or the file declares no
version.

#### new

`Client::new(address, actor)` constructs a client without making a request.
The address accepts `http://host:port` or `host:port`.

#### with_credential

`client.with_credential(credential)` returns the client configured to send the
credential as a bearer token.

#### address

`client.address()` reads the configured host and port.

#### actor

`client.actor()` reads the actor used by generated action methods.

#### prints

`client.prints()` calls the prints operation and returns `PrintsAnswer`: every
print, and `active`, the ID of the print the printer's current job belongs to
when it reports one. It is how a caller finds the `print_id` every other print
method takes.

#### status

`client.status(print_id)` calls the status operation and returns `StatusAnswer`.

#### context

`client.context(print_id)` returns `ContextAnswer`, including the latest image's
materialized path on the server's host.

#### image

`client.image(image_id)` returns `ImageAnswer` with the image record and path.

#### history

`client.history(print_id, limit)` returns `HistoryAnswer`; `limit` is optional.

#### events

`client.events(after, print_id, kinds, exclude_kinds, wait_s, limit)` reads the
event log after a cursor and returns `EventsAnswer`; every value is optional,
and each `kinds` and `exclude_kinds` entry is sent as a value of its own. Give
the answer's `cursor` as `after` to read on.

#### look

`client.look(print_id, wait_s)` returns the `Look`; `wait_s` is optional.

#### printer_look

`client.printer_look(wait_s)` takes a frame of the printer with no print named
and returns the `Look`, whose event and frame belong to no print; `wait_s` is
optional.

#### manifest_get

`client.manifest_get(print_id)` returns the print's `ManifestAnswer`.

#### manifest_set

`client.manifest_set(print_id, reason, manifest)` writes the manifest and returns
`ManifestAnswer`.

#### spools

`client.spools(include_retired)` reads every spool and returns `SpoolsAnswer`:
the one line per spool, the records and the charges held for a tool.

#### spool

`client.spool(spool_id)` reads one spool and returns `SpoolAnswer`.

#### printer_history

`client.printer_history(kinds, since, until, spool_id, before, limit)` reads one
page of the printer timeline and returns `TimelineAnswer`; each `kinds` entry is
sent as a `kinds` value of its own, and `next` is the `before` of the page after.

#### preflight

`client.preflight(file_name)` checks the spools loaded against one file and
returns `PreflightAnswer`.

#### pause

`client.pause(print_id, reason)` pauses the print and returns `ActionAnswer`.

#### resume

`client.resume(print_id, reason, user_approved)` resumes the print and returns
`ActionAnswer`. `user_approved` is optional; pass `true` once a person has
approved a resume during a printer stop.

#### cancel

`client.cancel(print_id, reason)` cancels the print and returns `ActionAnswer`.

#### start_print

`client.start_print(print_id, file_name, manifest, reason)` starts the named file
under its manifest and returns `ActionAnswer`.

#### set_feedrate_factor

`client.set_feedrate_factor(print_id, factor, reason, duration_s)` requests a
feedrate multiplier and returns `ActionAnswer`.

#### set_flowrate_factor

`client.set_flowrate_factor(print_id, factor, reason, duration_s)` requests a
flowrate multiplier and returns `ActionAnswer`.

#### set_tool_target_c

`client.set_tool_target_c(print_id, reason, target_c, tool, duration_s)` requests
a tool temperature and returns `ActionAnswer`.

#### set_bed_target_c

`client.set_bed_target_c(print_id, reason, target_c, duration_s)` requests a bed
temperature and returns `ActionAnswer`.

#### set_fan_percent

`client.set_fan_percent(print_id, percent, reason, duration_s)` requests a fan
percentage and returns `ActionAnswer`.

#### restore_chamber

`client.restore_chamber(print_id, reason)` sends the chamber's standing target and
fan mode again and returns `ActionAnswer`.

#### set_chamber_fan

`client.set_chamber_fan(print_id, percent, reason, duration_s)` holds the chamber's
fans at a percentage and returns `ActionAnswer`.

#### acknowledge_failure

`client.acknowledge_failure(print_id, disposition, event_id, reason)` records the
failure acknowledgement and returns `ActionAnswer`.

#### close_print

`client.close_print(print_id, outcome, reason)` closes a print record left open
and returns `ActionAnswer`.

#### register_spool

`client.register_spool(initial_g, material, name, reason, color, density_g_cm3,
diameter_mm, remaining_g, tare_g)` registers a spool and returns
`SpoolCommandAnswer`.

#### load_spool

`client.load_spool(spool_id, reason, tool)` loads a spool onto a tool and returns
`SpoolCommandAnswer`.

#### unload_spool

`client.unload_spool(spool_id, reason)` unloads a spool and returns
`SpoolCommandAnswer`.

#### adjust_spool

`client.adjust_spool(spool_id, reason, gross_g, remaining_g)` corrects a spool's
figure from exactly one of the two and returns `SpoolCommandAnswer`.

#### retire_spool

`client.retire_spool(spool_id, reason)` retires a spool and returns
`SpoolCommandAnswer`.

#### recover_status

`client.recover_status()` reads what every recovery action is checked against
now and returns `RecoveryStatus`.

#### recover_lift

`client.recover_lift(mm, reason)` lifts the nozzle away from the bed and
returns `RecoveryAnswer`; a refusal arrives as `ClientError::RecoveryRejected`.

#### recover_cool

`client.recover_cool(reason)` sets every heater's target to zero and returns
`RecoveryAnswer`.

#### recover_fan

`client.recover_fan(percent, reason)` sets the part-cooling fan and returns
`RecoveryAnswer`.

#### recover_heat

`client.recover_heat(reason, target_c, tool, clearance_asserted)` heats one tool
and returns `RecoveryAnswer`.

#### recover_park

`client.recover_park(reason, clearance_asserted)` parks the head and returns
`RecoveryAnswer`.

#### recover_home_xy

`client.recover_home_xy(reason, clearance_asserted)` homes X and Y and returns
`RecoveryAnswer`.

#### recover_home_z

`client.recover_home_z(reason, bed_clear_asserted)` homes Z and returns
`RecoveryAnswer`.

#### bed_clear

`client.bed_clear(reason)` records the operator's word that the bed is clear and
returns `BedClearAnswer`.

#### hold_setting

`client.hold_setting(print_id, setting, held, reason)` keeps one setting from the
agent, or releases it, and returns `SettingHeldPayload`.

#### report_fans

`client.report_fans(read_at, ...)` hands over what the chamber's fans were read
to do, each fan's power and speed together, and returns `PrinterFans`.

#### recheck_camera

`client.recheck_camera(print_id, reason)` judges the print's camera again on a
fresh frame and returns `RecheckCameraAnswer`.

#### check_camera

`client.check_camera(sheet, bed_z_mm)` checks the camera on the empty sheet at
the bed height `M114` read back while idle, and returns `CameraCheck`.

#### check_harness

`client.check_harness()` asks whether the supervising agent's harness can run a
turn right now and returns `HarnessReadiness`.

#### check_detector

`client.check_detector()` asks whether the failure detector's record is being
read right now and returns `DetectorReadiness`.

#### check_resume

`client.check_resume(print_id)` asks whether an open print is ready to resume
and what a resume puts back, and returns `ResumeCheck`.

#### call

`client.call(method, path, query, body)` is the generic transport entry used by
generated methods. It deserializes a successful answer into the caller's chosen
type and maps policy and printer refusals into `ClientError`. Applications use
the generated methods above for their typed arguments and reason validation.

#### of

`Rejection::of(answer)` extracts a typed rejection from a `RejectedAnswer` — an
action's answer or a spool command's — or returns `None` when its decision is
not a rejection.

#### payload_as

`event.payload_as::<P>()` reads an `EventRecord`'s payload as the type `P` its
kind declares — `Some(Ok(P))` when the event is under `P::KIND`, `Some(Err(_))`
when it is under that kind and the payload is not of the type, and `None` for an
event of any other kind, one this client knows or one it does not. `P` is any
type implementing the generated `EventPayloadKind` trait, which is the table
from kind name to payload type; `EVENT_KINDS` lists every kind it covers. A
kind a newer server writes flows through `EventRecord` untouched, with its
`kind` and its opaque `payload` preserved. The Python client's `payload_of(event,
kind)` and `EVENT_PAYLOAD_TYPES`, and the Node client's `payloadOf(event, kind)`,
`EventPayloads` and `EVENT_KINDS`, are the same table and accessor in those
languages.

#### reason_given

`reason_given(reason)` validates a reason locally, returning
`ClientError::NoReason` for an empty or whitespace-only value.

#### as_value

`as_value(value)` serializes a request value to JSON, returning
`ClientError::Unsendable` if serialization fails.

#### send

The private transport module's `send` function writes one HTTP request and
reads its status and body, rejecting an incomplete response. It is an internal
helper rather than a crate-root export; callers use `Client`.
