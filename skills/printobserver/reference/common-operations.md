# Common operations

At least one worked example of every operation this system serves, each a
sequence of commands you can run in the order it is given. This document covers
what to do before you start, the worked examples themselves, and supervising from
outside: what a supervisor that follows a print beside printobserver's own agent
must do at the print's milestones. If that is you, every frame you take is
`printobserver look` with no `--print-id`: the examples below that name the print
are printobserver's agent's, never yours.

Every example below was produced by running exactly the command shown against a
real server, and a committed check runs all of them again and refuses a document
whose shown output is not what the command printed. Nothing here is typed out by
hand.

## Before you start

Two environment variables tell the command where the server is and what
authenticates to it. Where the server is and what authenticates to it are never
arguments, so every example below is the command and nothing else.

- `PRINTOBSERVER_SERVER` — the address the supervisor is listening on.
- `PRINTOBSERVER_CREDENTIAL` — the credential you act with. A supervision turn
  is handed both in its environment — a credential minted for that turn alone —
  and runs every command as shown, with no `--config`. An operator holds the
  credential `printobserver credential issue` wrote into their own client
  configuration.

A configuration file's `[client]` table does the same job, as `server` and
`credential`, and `--config <path>` names one. With neither, the operator's own
`printobserver/client.toml` under their configuration home is read; the
supervisor writes none.

Six words in the examples stand for values that are yours rather than
this document's, and three stand for values that differ on every run:

- `PRINT_ID` — the print you are working on.
- `IMAGE_ID` — an image of it.
- `EVENT_ID` — an event of it.
- `FILE` — a file the printer has, as the printer names it.
- `SPOOL_ID` — a spool the ledger holds; `spools` lists every one.
- `READ_AT` — when you read the fans, in UTC, such as `2026-01-31T09:30:00Z`.
- `ID` — an identifier the server minted while answering.
- `TIMESTAMP` — an instant, in UTC.
- `STATE_DIR` — the state directory the server was configured with.

Each example shows what the command printed: standard output first and then
standard error, which is the order a terminal shows them in. Where the exit
status matters, `echo $?` is a command of the example like any other.

## The worked examples

### prints

Every print the supervisor holds, most recently opened first, and which of them
the printer's current job belongs to. This is where `PRINT_ID` comes from: start
a print in OctoPrint, run this, and take `active`.

When the printer reports a job it is printing or has paused and no open print is
that job, this read opens one for it — which is how a print started at the
printer has an identifier before Obico has reported anything. Reading it again
while the same job runs opens nothing further, and it asks the printer for
nothing but what it is doing. The first Obico alert about that job joins the
print this opened rather than opening a second.

An open print of the job's file is that job unless the job reports more than 120
seconds (the identity tolerance) less printing (`job.print_time_s`) than the print's `job_print_time_s`,
the longest it was seen printing: then it is a later job, the open print ends with
`a later job of the same file replaced it`, and the job gets a print of its own.
A pause never splits a print — OctoPrint takes a pause back out of the running
time when the job resumes — and a print with no `job_print_time_s`, or a job
reporting no running time, is matched by file name alone. What this keeps as one
print although it may be two: a later job first read after it has printed about
as long as the earlier job was last seen printing, or longer, and a later job
replacing one never seen printing.

A print ends when any read — this one, `status`, `context`, a supervision turn, a
start, or the supervisor's own start — finds its job no longer printing or
paused: its interventions are expired, it ends with `the print reached <state>`,
and its session is closed. A printer that cannot be read ends nothing.

An open print's `state` is the state it was opened in, which is `printing`
whether or not the printer is paused now. What the printer is doing is `status`'s
answer. When the printer cannot be read, the prints are still listed and
`active` is absent.

```console
$ printobserver prints
active: PRINT_ID
prints.0.file_name: FILE
prints.0.id: PRINT_ID
prints.0.job_print_time_s: 900
prints.0.job_started_at: TIMESTAMP
prints.0.narrowings: []
prints.0.opened_at: TIMESTAMP
prints.0.provider_print_id: 4211
prints.0.state: printing
```

### status

What the print and the machine are doing right now. This is the read to start
from when you want one line about where things stand.

```console
$ printobserver status --print-id PRINT_ID
detector.since: TIMESTAMP
detector.status: available
interventions: []
job.completion.out_of_range: false
job.completion.value: 0.42
job.estimated_print_time_s: 3600
job.file_name: FILE
job.file_origin: local
job.print_time_left_s: 1200
job.print_time_s: 900
job.size_bytes: 4211
job.state: printing
last_check_image: null
print.file_name: FILE
print.id: PRINT_ID
print.job_print_time_s: 900
print.job_started_at: TIMESTAMP
print.narrowings: []
print.opened_at: TIMESTAMP
print.provider_print_id: 4211
print.state: printing
printer.bed.actual_c.out_of_range: false
printer.bed.actual_c.value: 59.5
printer.bed.target_c.out_of_range: false
printer.bed.target_c.value: 60.0
printer.connection: printing
printer.observed_at: TIMESTAMP
printer.tools.0.actual_c.out_of_range: false
printer.tools.0.actual_c.value: 209.5
printer.tools.0.target_c.out_of_range: false
printer.tools.0.target_c.value: 210.0
```

### context

Everything one supervision turn is given, in one read: the printer, the job, the
bounds actually in force, the interventions still standing, the recent events,
and the path the latest image was materialized to.

```console
$ printobserver context --print-id PRINT_ID
context.bounds.allowed.bed_target.max: 110.0
context.bounds.allowed.bed_target.min: 0.0
context.bounds.allowed.chamber_fan.max: 100.0
context.bounds.allowed.chamber_fan.min: 0.0
context.bounds.allowed.fan.max: 100.0
context.bounds.allowed.fan.min: 0.0
context.bounds.allowed.feedrate.max: 1.5
context.bounds.allowed.feedrate.min: 0.5
context.bounds.allowed.flowrate.max: 1.1
context.bounds.allowed.flowrate.min: 0.9
context.bounds.allowed.tool_target:0.max: 260.0
context.bounds.allowed.tool_target:0.min: 0.0
context.detector: available
context.held_settings: []
context.interventions: []
context.latest_image.id: IMAGE_ID
context.latest_image.sha256: 106326ff23f8c012db471960fb919d702d7de21f86dd3170d6760b975d2d4674
context.newest_event: ID
context.print.id: PRINT_ID
context.print.state: printing
context.printer.bed.actual_c: 59.5
context.printer.bed.target_c: 60.0
context.printer.tools.0.actual_c: 209.5
context.printer.tools.0.target_c: 210.0
context.recent_events.0.id: ID
context.recent_events.0.kind: startup_reconciliation
context.recent_events.0.payload.outcome: print_adopted
context.recent_events.0.payload.print_id: PRINT_ID
context.recent_events.0.received_at: TIMESTAMP
context.recent_events.1.id: EVENT_ID
context.recent_events.1.kind: obico_failure_alert
context.recent_events.1.payload.ended_at: TIMESTAMP
context.recent_events.1.payload.file_name: FILE
context.recent_events.1.payload.is_warning: true
context.recent_events.1.payload.obico_print_id: 4211
context.recent_events.1.payload.print_paused: false
context.recent_events.1.payload.started_at: TIMESTAMP
context.recent_events.1.received_at: TIMESTAMP
image_path: STATE_DIR/images/10/106326ff23f8c012db471960fb919d702d7de21f86dd3170d6760b975d2d4674
```

### image

One image record and where its bytes are. The path is on the *server's* own
filesystem; nothing here transports image content.

```console
$ printobserver image --image-id IMAGE_ID
path: STATE_DIR/images/10/106326ff23f8c012db471960fb919d702d7de21f86dd3170d6760b975d2d4674
record.byte_len: 38
record.content_type: image/jpeg
record.event_id: EVENT_ID
record.fetched_at: TIMESTAMP
record.id: IMAGE_ID
record.print_id: PRINT_ID
record.relative_path: images/10/106326ff23f8c012db471960fb919d702d7de21f86dd3170d6760b975d2d4674
record.sha256: 106326ff23f8c012db471960fb919d702d7de21f86dd3170d6760b975d2d4674
record.source_url: http://a-detector.invalid/snapshot.jpg
```

### history

The print's events, newest first. `--limit` is how many to answer.

```console
$ printobserver history --print-id PRINT_ID --limit 1
events.0.id: ID
events.0.kind: startup_reconciliation
events.0.payload.outcome: print_adopted
events.0.payload.print_id: PRINT_ID
events.0.print_id: PRINT_ID
events.0.received_at: TIMESTAMP
events.0.source: system
```

### events

The event log in the order it was stored, after a cursor: this print's events
and the printer's, filtered by kind, waiting up to `--wait-s` seconds for one to
pass. Give the answer's `cursor` as `--after` to read on; `print_ended` is the
print's end, whatever the filters say, and `null` while it runs. `watch` follows
this read as one stream until the print ends.

```console
$ printobserver events --print-id PRINT_ID --kinds startup_reconciliation --limit 1
cursor: ID
events.0.id: ID
events.0.kind: startup_reconciliation
events.0.payload.outcome: print_adopted
events.0.payload.print_id: PRINT_ID
events.0.print_id: PRINT_ID
events.0.received_at: TIMESTAMP
events.0.source: system
print_ended: null
```

### manifest_get

The manifest the print is running under, and every range it asked wider than the
safety envelope allows.

```console
$ printobserver manifest-get --print-id PRINT_ID
narrowings: []
```

### manifest_set

Replace that manifest. It carries a reason, because a manifest narrows what any
actor may ask for: replacing one changes the bounds rather than annotating them.

```console
$ printobserver manifest-set --print-id PRINT_ID --reason "the operator re-sliced this job at 0.6mm" --manifest '{"file_name":"FILE","material":"PLA","nozzle_diameter_mm":0.6,"slicer_profile":"draft","sheet":"smooth-pei","allowed":{"feedrate":{"min":0.8,"max":1.2}},"metadata":{}}'
manifest.allowed.feedrate.max: 1.2
manifest.allowed.feedrate.min: 0.8
manifest.file_name: FILE
manifest.material: PLA
manifest.metadata: {}
manifest.nozzle_diameter_mm: 0.6
manifest.sheet: smooth-pei
manifest.slicer_profile: draft
narrowings: []
```

### set_feedrate_factor

Slow the print down or speed it up. Give `--duration-s` and the supervisor puts
the old value back when the time is up.

```console
$ printobserver set-feedrate-factor --print-id PRINT_ID --actor operator --factor 0.9 --duration-s 600 --reason "slowing down while the first layer settles"
intervention.action_id: ID
intervention.adjustable: feedrate
intervention.applied_at: TIMESTAMP
intervention.applied_value: 0.9
intervention.expires_at: TIMESTAMP
intervention.id: ID
intervention.outcome: still_active
intervention.print_id: PRINT_ID
intervention.prior_value: 1.0
nozzle.message: Speed went to 90% on this print, and the nozzle stays at 210 C: this print's material is not known, because its start was not checked through printobserver.
nozzle.outcome: no_entry
nozzle.target_c: 210.0
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: set_feedrate_factor
record.request.action.actor: operator
record.request.action.duration_s: 600
record.request.action.factor: 0.9
record.request.action.reason: slowing down while the first layer settles
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

Ask for a value the bounds do not allow and the answer is a rejection carrying
what you asked for and what was allowed, which is what a second, acceptable
request is composed from:

```console
$ printobserver set-feedrate-factor --print-id PRINT_ID --actor operator --factor 2.5 --reason "asking for more than the envelope allows"
record.decision.rejected.out_of_bounds.adjustable: feedrate
record.decision.rejected.out_of_bounds.allowed.max: 1.2
record.decision.rejected.out_of_bounds.allowed.min: 0.8
record.decision.rejected.out_of_bounds.requested: 2.5
record.id: ID
record.print_id: PRINT_ID
record.request.action.action: set_feedrate_factor
record.request.action.actor: operator
record.request.action.factor: 2.5
record.request.action.reason: asking for more than the envelope allows
record.request.actor: operator
record.request.requested_at: TIMESTAMP
the supervisor's policy refused this action: out_of_bounds. It was asked for 2.5, and what is allowed is {"max":1.2,"min":0.8}. Ask again inside what the answer says is allowed
$ echo $?
5
```

### set_flowrate_factor

Change how much filament is extruded per unit of travel.

```console
$ printobserver set-flowrate-factor --print-id PRINT_ID --actor operator --factor 1.05 --duration-s 900 --reason "compensating for a slightly under-extruding spool"
intervention.action_id: ID
intervention.adjustable: flowrate
intervention.applied_at: TIMESTAMP
intervention.applied_value: 1.05
intervention.expires_at: TIMESTAMP
intervention.id: ID
intervention.outcome: still_active
intervention.print_id: PRINT_ID
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: set_flowrate_factor
record.request.action.actor: operator
record.request.action.duration_s: 900
record.request.action.factor: 1.05
record.request.action.reason: compensating for a slightly under-extruding spool
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

### set_tool_target_c

Set one tool's target temperature. `--tool` is which one.

```console
$ printobserver set-tool-target-c --print-id PRINT_ID --actor operator --tool 0 --target-c 208 --duration-s 1200 --reason "raising the nozzle to improve layer adhesion"
intervention.action_id: ID
intervention.adjustable: tool_target:0
intervention.applied_at: TIMESTAMP
intervention.applied_value: 208.0
intervention.expires_at: TIMESTAMP
intervention.id: ID
intervention.outcome: still_active
intervention.print_id: PRINT_ID
intervention.prior_value: 210.0
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: set_tool_target_c
record.request.action.actor: operator
record.request.action.duration_s: 1200
record.request.action.reason: raising the nozzle to improve layer adhesion
record.request.action.target_c: 208.0
record.request.action.tool: 0
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

### set_bed_target_c

Set the bed's target temperature.

```console
$ printobserver set-bed-target-c --print-id PRINT_ID --actor operator --target-c 62 --duration-s 1200 --reason "warming the bed to hold the first layer down"
intervention.action_id: ID
intervention.adjustable: bed_target
intervention.applied_at: TIMESTAMP
intervention.applied_value: 62.0
intervention.expires_at: TIMESTAMP
intervention.id: ID
intervention.outcome: still_active
intervention.print_id: PRINT_ID
intervention.prior_value: 60.0
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: set_bed_target_c
record.request.action.actor: operator
record.request.action.duration_s: 1200
record.request.action.reason: warming the bed to hold the first layer down
record.request.action.target_c: 62.0
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

### set_fan_percent

Set the part-cooling fan.

```console
$ printobserver set-fan-percent --print-id PRINT_ID --actor operator --percent 80 --duration-s 300 --reason "more cooling over a small overhang"
intervention.action_id: ID
intervention.adjustable: fan
intervention.applied_at: TIMESTAMP
intervention.applied_value: 80.0
intervention.expires_at: TIMESTAMP
intervention.id: ID
intervention.outcome: still_active
intervention.print_id: PRINT_ID
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: set_fan_percent
record.request.action.actor: operator
record.request.action.duration_s: 300
record.request.action.percent: 80.0
record.request.action.reason: more cooling over a small overhang
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

### set_chamber_fan

Hold the chamber's fans at a speed. With a duration, its expiry puts back how
they ran before it.

```console
$ printobserver set-chamber-fan --print-id PRINT_ID --actor operator --percent 60 --duration-s 600 --reason "the chamber runs hot over its target"
intervention.action_id: ID
intervention.adjustable: chamber_fan
intervention.applied_at: TIMESTAMP
intervention.applied_value: 60.0
intervention.expires_at: TIMESTAMP
intervention.id: ID
intervention.outcome: still_active
intervention.print_id: PRINT_ID
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: set_chamber_fan
record.request.action.actor: operator
record.request.action.duration_s: 600
record.request.action.percent: 60.0
record.request.action.reason: the chamber runs hot over its target
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

### restore_chamber

Send the chamber's standing target and fan mode again: a person's own where
they set one, else the file's target with the fans back on their own. A
`chamber_heat_warning` naming a target the printer never received gives this
command whole, with the print's id and its reason in it.

```console
$ printobserver restore-chamber --print-id PRINT_ID --actor operator --reason "OctoPrint dropped the chamber target"
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: restore_chamber
record.request.action.actor: operator
record.request.action.reason: OctoPrint dropped the chamber target
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

### hold_setting

Keep one setting for the rest of the print, as the operator: the agent's
request to change it is refused as `held_by_operator`, and yours is not. Nothing
is sent to the printer. `--held false` releases it.

```console
$ printobserver hold-setting --print-id PRINT_ID --actor operator --setting chamber_fan --held true --reason "the fans are loud at night"
held: true
reason: the fans are loud at night
setting: chamber_fan
value.percent: 60.0
$ printobserver hold-setting --print-id PRINT_ID --actor operator --setting chamber_fan --held false --reason "the agent may change them again"
held: false
reason: the agent may change them again
setting: chamber_fan
value.percent: 60.0
```

### report_fans

Give printobserver what the chamber's fans were read to do on the printer,
within 60 seconds of reading them: `OctoPrint` carries no reading of them. Name
the fans you read, at least one, each with its power and its speed.

```console
$ printobserver report-fans --actor operator --read-at READ_AT --chamber-1-percent 0 --chamber-1-rpm 0 --chamber-2-percent 0 --chamber-2-rpm 0 --filtration-percent 53 --filtration-rpm 1787
chamber_1_percent: 0.0
chamber_1_rpm: 0.0
chamber_2_percent: 0.0
chamber_2_rpm: 0.0
filtration_percent: 53.0
filtration_rpm: 1787.0
read_at: READ_AT
```

### pause

Pause the print. Valid only while the printer is printing.

```console
$ printobserver pause --print-id PRINT_ID --actor operator --reason "the operator wants to look at the part"
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: pause
record.request.action.actor: operator
record.request.action.reason: the operator wants to look at the part
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

### check_resume

Before resuming, ask whether the print is ready, as the operator. Nothing is
sent to the printer. `next_step` says what to do — `resume`,
`continue_at_printer`, `wait` or `warm_nozzle_first` — and `will_restore` what
a resume puts back once the print moves, each item with whose value it is.

```console
$ printobserver check-resume --print-id PRINT_ID
chamber.actual_c: null
chamber.ready: true
chamber.target_c: null
held_by: octoprint
look_for: []
message: The print is ready to resume: the nozzle reads 210 C against the 208 C the print starts again with. Once the print moves, printobserver puts back the chamber fans at 60% (a person's), the flow at 105% (a person's), the speed at 90% (a person's), and the nozzle at 208 C (a person's). printobserver restarted during this print, so nothing set before the restart was put back: check the speed, the flow, the nozzle, the chamber and the fans at the printer.
next_step: resume
nozzle.actual_c: 209.5
nozzle.heater_off: false
nozzle.ready: true
nozzle.reheats_itself: false
nozzle.target_c: 208.0
paused_s: null
ready: true
reasons.0: settings_before_restart_unknown
stopped_by: null
will_restore.0.setting: chamber_fans
will_restore.0.source: operator
will_restore.0.value.percent: 60.0
will_restore.1.setting: flow
will_restore.1.source: operator
will_restore.1.value.percent: 105.0
will_restore.2.setting: speed
will_restore.2.source: operator
will_restore.2.value.percent: 90.0
will_restore.3.setting: nozzle
will_restore.3.source: operator
will_restore.3.value.celsius: 208.0
```

### resume

Resume it. Valid only while the printer is paused.

```console
$ printobserver resume --print-id PRINT_ID --actor operator --reason "the part looks fine, carrying on"
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: resume
record.request.action.actor: operator
record.request.action.reason: the part looks fine, carrying on
record.request.actor: operator
record.request.requested_at: TIMESTAMP
resume.chamber.actual_c: null
resume.chamber.ready: true
resume.chamber.target_c: null
resume.held_by: octoprint
resume.look_for: []
resume.message: The print is ready to resume: the nozzle reads 210 C against the 208 C the print starts again with. Once the print moves, printobserver puts back the chamber fans at 60% (a person's), the flow at 105% (a person's), the speed at 90% (a person's), and the nozzle at 208 C (a person's). printobserver restarted during this print, so nothing set before the restart was put back: check the speed, the flow, the nozzle, the chamber and the fans at the printer.
resume.next_step: resume
resume.nozzle.actual_c: 209.5
resume.nozzle.heater_off: false
resume.nozzle.ready: true
resume.nozzle.reheats_itself: false
resume.nozzle.target_c: 208.0
resume.paused_s: null
resume.ready: true
resume.reasons.0: settings_before_restart_unknown
resume.stopped_by: null
resume.will_restore.0.setting: chamber_fans
resume.will_restore.0.source: operator
resume.will_restore.0.value.percent: 60.0
resume.will_restore.1.setting: flow
resume.will_restore.1.source: operator
resume.will_restore.1.value.percent: 105.0
resume.will_restore.2.setting: speed
resume.will_restore.2.source: operator
resume.will_restore.2.value.percent: 90.0
resume.will_restore.3.setting: nozzle
resume.will_restore.3.source: operator
resume.will_restore.3.value.celsius: 208.0
```

### cancel

Cancel it. Valid while the printer is printing or paused.

```console
$ printobserver cancel --print-id PRINT_ID --actor operator --reason "the part has come off the bed and is not recoverable"
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: cancel
record.request.action.actor: operator
record.request.action.reason: the part has come off the bed and is not recoverable
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

### start_print

Start a print of a named file, bounded by a manifest. Valid only while the
printer is operational. A start opens a print of its own when no print is open,
so `record.print_id` names the print the job runs under and its manifest is
attached to: act on that print afterwards. The examples below this one do.
With no print open the start opens its own, so a first start names no
`--print-id`: the program makes the call under an identifier it mints, and
`record.print_id` names the print to act on next. A `--print-id` that is no
print's identifier is refused, saying what to pass.
The manifest's `sheet` names the build sheet that is down; a start naming none
is refused. `--override-material-check true` and `--override-sheet-check true`
start one the material or sheet check refused, as the operator alone.

Before a start, take the printer's look and open its frame: the start below is
the one made when that frame shows a clear bed and the smooth PEI sheet, and the
spool loaded is PLA, which that sheet suits.

```console
$ printobserver start-print --actor operator --file-name FILE --manifest '{"file_name":"FILE","material":"PLA","nozzle_diameter_mm":0.4,"slicer_profile":"draft","sheet":"smooth-pei","allowed":{},"metadata":{}}' --reason "the camera's frame shows a clear bed and the smooth PEI sheet, which suits the loaded PLA"
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: ID
record.request.action.action: start_print
record.request.action.actor: operator
record.request.action.file_name: FILE
record.request.action.manifest.allowed: {}
record.request.action.manifest.file_name: FILE
record.request.action.manifest.material: PLA
record.request.action.manifest.metadata: {}
record.request.action.manifest.nozzle_diameter_mm: 0.4
record.request.action.manifest.sheet: smooth-pei
record.request.action.manifest.slicer_profile: draft
record.request.action.reason: the camera's frame shows a clear bed and the smooth PEI sheet, which suits the loaded PLA
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

### acknowledge_failure

Write down what was made of a failure event and what should happen next. It asks
nothing of the machine and is valid from every state, which is what makes it the
way an observation is put into the record.

```console
$ printobserver acknowledge-failure --print-id PRINT_ID --actor operator --event-id EVENT_ID --disposition watch --reason "a few thin strands in the alert image, not clearly growing; watching it"
record.decision: accepted
record.executed_at: TIMESTAMP
record.id: ID
record.outcome: succeeded
record.print_id: PRINT_ID
record.request.action.action: acknowledge_failure
record.request.action.actor: operator
record.request.action.disposition: watch
record.request.action.event_id: EVENT_ID
record.request.action.reason: a few thin strands in the alert image, not clearly growing; watching it
record.request.actor: operator
record.request.requested_at: TIMESTAMP
```

### close_print

Close a print record printobserver left open — a print that stopped while
nothing was watching — with the outcome you judge it ended with. It is refused
while the printer still shows that record's file running, as here, where the
print this page started is printing:

```console
$ printobserver close-print --print-id PRINT_ID --actor operator --outcome interrupted --reason "the printer lost power and the print is over"
record.decision.rejected.print_still_active.state: printing
record.id: ID
record.print_id: PRINT_ID
record.request.action.action: close_print
record.request.action.actor: operator
record.request.action.outcome: interrupted
record.request.action.reason: the printer lost power and the print is over
record.request.actor: operator
record.request.requested_at: TIMESTAMP
the supervisor's policy refused this action: print_still_active. Ask again inside what the answer says is allowed
$ echo $?
5
```

### look

Supervising from outside? Your look names no print: `printobserver look`, as
[Supervising from outside](#supervising-from-outside) shows.

See the print as it is now rather than as it was when its event arrived. A look
takes a fresh frame from the camera the supervisor is configured with, reads the
printer and the job again, and writes itself into the print's history with the
frame as its image, so every frame stays in the record. Open the frame at the
`image_path` it answers exactly as you open the context's.

`--wait-s` waits that many seconds first, at most 90, so a few looks in a row
watch a defect grow or settle. A look inside a turn returns the moment a new
event arrives for its print and answers it under `arrived`: that is how a later
alert reaches the agent already watching the print rather than a second one.
`detector_paused` says whether the detector's pause is what is holding the print.
A supervision turn handed its event's image is allowed no look: it decides on
the image in hand.

```console
$ printobserver look --print-id PRINT_ID --wait-s 1
detector_paused: false
event.id: ID
event.image.id: ID
event.image.sha256: 4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4
event.kind: camera_look
event.payload.delivered: []
event.payload.frame_captured_at: TIMESTAMP
event.payload.waited_s: 1
event.print_id: PRINT_ID
event.received_at: TIMESTAMP
event.source: system
frame.id: ID
frame.sha256: 4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4
image_fallback.code: no_calibration
image_fallback.message: no camera calibration is configured
image_kind: whole_frame
image_note: the whole camera frame, scaled to fit 1280x720 and uncropped, with no plan drawn on it, because no camera calibration is configured
image_path: STATE_DIR/images/4f/4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4
job.completion.out_of_range: false
job.completion.value: 0.42
job.estimated_print_time_s: 3600
job.file_name: FILE
job.file_origin: local
job.print_time_left_s: 1200
job.print_time_s: 900
job.size_bytes: 4211
job.state: printing
printer.bed.actual_c.out_of_range: false
printer.bed.actual_c.value: 59.5
printer.bed.target_c.out_of_range: false
printer.bed.target_c.value: 60.0
printer.connection: printing
printer.observed_at: TIMESTAMP
printer.tools.0.actual_c.out_of_range: false
printer.tools.0.actual_c.value: 209.5
printer.tools.0.target_c.out_of_range: false
printer.tools.0.target_c.value: 210.0
```

A look with no `--print-id` is the printer's: the way to get a frame on demand
before a print, between prints and after one — the bed check before a start,
say. It takes a frame now, keeps it with its look in the printer's own history,
belonging to no print, and answers at `image_path` that frame, dimmed beyond
the sheet and its clips where the sheet's whole outline is found, over a
close-up of the sheet's edges and clips and, under that, each of the sheet's
corners the frame shows enlarged at least four times; it waits
on nothing a print's agent is owed, so it never takes an event meant for one,
and it answers nothing under `arrived`. It is the operator's: a supervision
turn's credential is refused it. `printobserver image` reads the frame back with
the operator's credential.

```console
$ printobserver look --wait-s 0
detector_paused: false
event.id: ID
event.image.id: ID
event.image.sha256: 4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4
event.kind: camera_look
event.payload.delivered: []
event.payload.frame_captured_at: TIMESTAMP
event.payload.waited_s: 0
event.received_at: TIMESTAMP
event.source: system
frame.id: ID
frame.sha256: 4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4
image_fallback.code: no_print
image_fallback.message: no print is named, so there is no planned toolpath to draw on it
image_kind: whole_frame
image_note: the whole camera frame, scaled to fit 1280x720 and uncropped, because no print is named, so there is no planned toolpath to draw on it, as panel 1; panel 2 under it is a close-up of the sheet's edges and clips at twice that scale, cut from the full frame, each edge unrolled into a strip named by the way it faces, outside up and sheet down; panel 3 under that is each of the sheet's corners the frame shows, where its clips stand, as the frame shows it at four times panel 1's scale or more, cut from the full frame: a strand by a clip, however pale, is a band with edges running along the rim there, and is debris; the sheet's logo, holes and glare make no such band; the sheet's whole outline was not found in it, so sheet a part could sit on is hidden, and this frame cannot show the bed clear; nothing in panel 1 is dimmed
image_path: STATE_DIR/check-images/4f-4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4-1280x720-undimmed-sheet-edges.jpg
job.completion.out_of_range: false
job.completion.value: 0.42
job.estimated_print_time_s: 3600
job.file_name: FILE
job.file_origin: local
job.print_time_left_s: 1200
job.print_time_s: 900
job.size_bytes: 4211
job.state: printing
printer.bed.actual_c.out_of_range: false
printer.bed.actual_c.value: 59.5
printer.bed.target_c.out_of_range: false
printer.bed.target_c.value: 60.0
printer.connection: printing
printer.observed_at: TIMESTAMP
printer.tools.0.actual_c.out_of_range: false
printer.tools.0.actual_c.value: 209.5
printer.tools.0.target_c.out_of_range: false
printer.tools.0.target_c.value: 210.0
```

### register_spool

Put a spool on the shelf into the ledger. `--initial-g` is the filament on it
full; give `--remaining-g` for a roll already started, and `--tare-g`, the empty
spool's own weight, so it can be corrected from a scale reading later. A
material with a known density needs no `--density-g-cm3`.

```console
$ printobserver register-spool --name "PLA white" --material PLA --color white --initial-g 1000 --tare-g 250 --actor operator --reason "a new roll on the shelf"
decision: accepted
events.0.id: ID
events.0.kind: spool_registered
events.0.payload.actor: operator
events.0.payload.reason: a new roll on the shelf
events.0.payload.spool.color: white
events.0.payload.spool.density_g_cm3: 1.24
events.0.payload.spool.diameter_mm: 1.75
events.0.payload.spool.id: ID
events.0.payload.spool.initial_g: 1000.0
events.0.payload.spool.lifecycle.state: shelved
events.0.payload.spool.material: PLA
events.0.payload.spool.name: PLA white
events.0.payload.spool.registered_at: TIMESTAMP
events.0.payload.spool.remaining_g: 1000.0
events.0.payload.spool.tare_g: 250.0
events.0.payload.spool.trust.state: verified
events.0.payload.spool.updated_at: TIMESTAMP
events.0.received_at: TIMESTAMP
events.0.source: operator
spool.color: white
spool.density_g_cm3: 1.24
spool.diameter_mm: 1.75
spool.id: ID
spool.initial_g: 1000.0
spool.lifecycle.state: shelved
spool.material: PLA
spool.name: PLA white
spool.registered_at: TIMESTAMP
spool.remaining_g: 1000.0
spool.tare_g: 250.0
spool.trust.state: verified
spool.updated_at: TIMESTAMP
```

### load_spool

Say which spool is on a tool. Loading onto an occupied tool swaps the spool
there off it in the same write; during a print, what the tool fed up to now is
charged to the spool that was feeding it.

```console
$ printobserver load-spool --spool-id SPOOL_ID --tool 0 --actor operator --reason "the black roll is going on the printer"
decision: accepted
events.0.id: ID
events.0.kind: spool_loaded
events.0.payload.actor: operator
events.0.payload.reason: the black roll is going on the printer
events.0.payload.spool_id: SPOOL_ID
events.0.payload.tool: 0
events.0.print_id: PRINT_ID
events.0.received_at: TIMESTAMP
events.0.source: operator
spool.density_g_cm3: 1.24
spool.diameter_mm: 1.75
spool.id: SPOOL_ID
spool.initial_g: 1000.0
spool.lifecycle.state: loaded
spool.lifecycle.tool: 0
spool.material: PLA
spool.name: PLA black
spool.registered_at: TIMESTAMP
spool.remaining_g: 1000.0
spool.tare_g: 250.0
spool.trust.state: verified
spool.updated_at: TIMESTAMP
```

### spools

Every spool, and what each holds at a glance: the `at_a_glance` lines come first,
one per spool, before the charges a tool is holding (`pending`) and the whole
records. `--include-retired true` lists the retired spools too.

```console
$ printobserver spools
at_a_glance.0: PLA black | PLA | 1000.0 g of 1000.0 g left | on tool 0 | verified
at_a_glance.1: PLA white | PLA | 1000.0 g of 1000.0 g left | not loaded | verified
pending: []
spools.0.density_g_cm3: 1.24
spools.0.diameter_mm: 1.75
spools.0.id: ID
spools.0.initial_g: 1000.0
spools.0.lifecycle.state: loaded
spools.0.lifecycle.tool: 0
spools.0.material: PLA
spools.0.name: PLA black
spools.0.registered_at: TIMESTAMP
spools.0.remaining_g: 1000.0
spools.0.tare_g: 250.0
spools.0.trust.state: verified
spools.0.updated_at: TIMESTAMP
spools.1.color: white
spools.1.density_g_cm3: 1.24
spools.1.diameter_mm: 1.75
spools.1.id: ID
spools.1.initial_g: 1000.0
spools.1.lifecycle.state: shelved
spools.1.material: PLA
spools.1.name: PLA white
spools.1.registered_at: TIMESTAMP
spools.1.remaining_g: 1000.0
spools.1.tare_g: 250.0
spools.1.trust.state: verified
spools.1.updated_at: TIMESTAMP
```

### spool

One spool's whole record — its marks, if anything put its figure in doubt — and
the newest of the printer's events that name it.

```console
$ printobserver spool --spool-id SPOOL_ID
recent.0.id: ID
recent.0.kind: spool_loaded
recent.0.payload.actor: operator
recent.0.payload.reason: the black roll is going on the printer
recent.0.payload.spool_id: SPOOL_ID
recent.0.payload.tool: 0
recent.0.print_id: PRINT_ID
recent.0.received_at: TIMESTAMP
recent.0.source: operator
recent.1.id: ID
recent.1.kind: spool_registered
recent.1.payload.actor: operator
recent.1.payload.reason: a roll on the shelf, registered before it is used
recent.1.payload.spool.density_g_cm3: 1.24
recent.1.payload.spool.diameter_mm: 1.75
recent.1.payload.spool.id: SPOOL_ID
recent.1.payload.spool.initial_g: 1000.0
recent.1.payload.spool.lifecycle.state: shelved
recent.1.payload.spool.material: PLA
recent.1.payload.spool.name: PLA black
recent.1.payload.spool.registered_at: TIMESTAMP
recent.1.payload.spool.remaining_g: 1000.0
recent.1.payload.spool.tare_g: 250.0
recent.1.payload.spool.trust.state: verified
recent.1.payload.spool.updated_at: TIMESTAMP
recent.1.received_at: TIMESTAMP
recent.1.source: operator
spool.density_g_cm3: 1.24
spool.diameter_mm: 1.75
spool.id: SPOOL_ID
spool.initial_g: 1000.0
spool.lifecycle.state: loaded
spool.lifecycle.tool: 0
spool.material: PLA
spool.name: PLA black
spool.registered_at: TIMESTAMP
spool.remaining_g: 1000.0
spool.tare_g: 250.0
spool.trust.state: verified
spool.updated_at: TIMESTAMP
```

### adjust_spool

Correct a spool's figure after weighing it. `--gross-g` is the scale reading of
the whole spool, which its tare turns into what is left; `--remaining-g` gives
what is left directly. Give one of the two. A correction clears every mark the
spool held.

```console
$ printobserver adjust-spool --spool-id SPOOL_ID --gross-g 900 --actor operator --reason "weighed it on the kitchen scale"
decision: accepted
events.0.id: ID
events.0.kind: spool_adjusted
events.0.payload.actor: operator
events.0.payload.gross_g: 900.0
events.0.payload.reason: weighed it on the kitchen scale
events.0.payload.remaining_after_g: 650.0
events.0.payload.remaining_before_g: 1000.0
events.0.payload.spool_id: SPOOL_ID
events.0.print_id: PRINT_ID
events.0.received_at: TIMESTAMP
events.0.source: operator
spool.density_g_cm3: 1.24
spool.diameter_mm: 1.75
spool.id: SPOOL_ID
spool.initial_g: 1000.0
spool.lifecycle.state: loaded
spool.lifecycle.tool: 0
spool.material: PLA
spool.name: PLA black
spool.registered_at: TIMESTAMP
spool.remaining_g: 650.0
spool.tare_g: 250.0
spool.trust.state: verified
spool.updated_at: TIMESTAMP
```

### preflight

Whether the spools loaded hold enough for a file, checked the way a start checks
it, without starting anything or writing anything down. Here OctoPrint has no
analysis of the file, so the spool on tool 0 is `no_analysis`; with one, each tool
carries what the print needs from it, the buffer asked beyond that and what the
spool holds. A start refused by this check prints those figures and what
settles them, and `--override-filament-check true` on `start-print` starts it
anyway. `material` says whether the file was sliced for the spool on tool 0 —
here the machine answers none of the file's settings, so it is refused as
`unread` — and `--sheet` adds whether that sheet suits the spool's material.

```console
$ printobserver preflight --file-name FILE --sheet smooth-pei
preflight.checked_at: TIMESTAMP
preflight.file_name: FILE
preflight.material.objection.cause: unread
preflight.material.objection.detail: the printer answered something unreadable: /api/files/local/FILE answered something this port could not read: missing field `name` at line 1 column 184
preflight.material.objection.file_name: FILE
preflight.material.objection.loaded: PLA
preflight.material.objection.spool.id: ID
preflight.material.objection.spool.name: PLA black
preflight.material.objection.tool: 0
preflight.material.verdict: refused
preflight.sheet.allowed.0: smooth-pei
preflight.sheet.material: PLA
preflight.sheet.sheet: smooth-pei
preflight.sheet.verdict: passed
preflight.tools.0.result.remaining_g: 650.0
preflight.tools.0.result.spool.id: ID
preflight.tools.0.result.spool.name: PLA black
preflight.tools.0.result.verdict: no_analysis
preflight.tools.0.tool: 0
preflight.verdict: no_analysis
```

### unload_spool

Take a spool off its tool.

```console
$ printobserver unload-spool --spool-id SPOOL_ID --actor operator --reason "swapping colours for the next job"
decision: accepted
events.0.id: ID
events.0.kind: spool_unloaded
events.0.payload.actor: operator
events.0.payload.reason: swapping colours for the next job
events.0.payload.spool_id: SPOOL_ID
events.0.payload.tool: 0
events.0.print_id: PRINT_ID
events.0.received_at: TIMESTAMP
events.0.source: operator
spool.density_g_cm3: 1.24
spool.diameter_mm: 1.75
spool.id: SPOOL_ID
spool.initial_g: 1000.0
spool.lifecycle.state: shelved
spool.material: PLA
spool.name: PLA black
spool.registered_at: TIMESTAMP
spool.remaining_g: 650.0
spool.tare_g: 250.0
spool.trust.state: verified
spool.updated_at: TIMESTAMP
```

### printer_history

The printer's own history, newest first: here narrowed to two kinds — `--kinds`
may be given any number of times — and to one spool, one event to a page.
`next` is what to give as `--before` for the page after; it is absent on the
last. `--limit` is 100 when left out, and more than 1,000 is refused.

```console
$ printobserver printer-history --spool-id SPOOL_ID --kinds spool_adjusted --kinds spool_unloaded --limit 1
events.0.id: ID
events.0.kind: spool_unloaded
events.0.payload.actor: operator
events.0.payload.reason: swapping colours for the next job
events.0.payload.spool_id: SPOOL_ID
events.0.payload.tool: 0
events.0.print_id: PRINT_ID
events.0.received_at: TIMESTAMP
events.0.source: operator
next: ID
```

### retire_spool

Retire a spool that is used up. A retired spool is on no tool: retiring one
that is loaded takes it off, charging it first for what it fed of a print
running now. It takes no further command: a load of it afterwards is the
ledger's refusal, whose cause is `retired_spool`, and exits with the rejected
status.

```console
$ printobserver retire-spool --spool-id SPOOL_ID --actor operator --reason "the roll is used up"
decision: accepted
events.0.id: ID
events.0.kind: spool_retired
events.0.payload.actor: operator
events.0.payload.reason: the roll is used up
events.0.payload.remaining_g: 650.0
events.0.payload.spool_id: SPOOL_ID
events.0.print_id: PRINT_ID
events.0.received_at: TIMESTAMP
events.0.source: operator
spool.density_g_cm3: 1.24
spool.diameter_mm: 1.75
spool.id: SPOOL_ID
spool.initial_g: 1000.0
spool.lifecycle.at: TIMESTAMP
spool.lifecycle.state: retired
spool.material: PLA
spool.name: PLA black
spool.registered_at: TIMESTAMP
spool.remaining_g: 650.0
spool.tare_g: 250.0
spool.trust.state: verified
spool.updated_at: TIMESTAMP
$ printobserver load-spool --spool-id SPOOL_ID --tool 0 --actor operator --reason "putting it back on"
decision.rejected.spool_refused.cause.cause: retired_spool
decision.rejected.spool_refused.cause.spool_id: SPOOL_ID
decision.rejected.spool_refused.message: spool PLA black is retired and takes no further command; register a new spool instead
events.0.id: ID
events.0.kind: spool_command_rejected
events.0.payload.command.actor: operator
events.0.payload.command.command: load_spool
events.0.payload.command.reason: putting it back on
events.0.payload.command.spool_id: SPOOL_ID
events.0.payload.command.tool: 0
events.0.payload.decision.rejected.spool_refused.cause.cause: retired_spool
events.0.payload.decision.rejected.spool_refused.cause.spool_id: SPOOL_ID
events.0.payload.decision.rejected.spool_refused.message: spool PLA black is retired and takes no further command; register a new spool instead
events.0.print_id: PRINT_ID
events.0.received_at: TIMESTAMP
events.0.source: operator
spool.density_g_cm3: 1.24
spool.diameter_mm: 1.75
spool.id: SPOOL_ID
spool.initial_g: 1000.0
spool.lifecycle.at: TIMESTAMP
spool.lifecycle.state: retired
spool.material: PLA
spool.name: PLA black
spool.registered_at: TIMESTAMP
spool.remaining_g: 650.0
spool.tare_g: 250.0
spool.trust.state: verified
spool.updated_at: TIMESTAMP
the supervisor's spool ledger refused this command: spool_refused (retired_spool). spool PLA black is retired and takes no further command; register a new spool instead
$ echo $?
5
```

### recover_status

After a print fails, read what moving the printer is checked against before
moving it: whether Z is trusted, what the last print left on the bed, and what
each recovery would meet now.

```console
$ printobserver recover-status
actions.0.action: recover_lift
actions.0.allowed: false
actions.0.refusal.print_running.state: printing
actions.1.action: recover_cool
actions.1.allowed: false
actions.1.refusal.print_running.state: printing
actions.2.action: recover_fan
actions.2.allowed: false
actions.2.refusal.print_running.state: printing
actions.3.action: recover_heat
actions.3.allowed: false
actions.3.refusal.print_running.state: printing
actions.4.action: recover_park
actions.4.allowed: false
actions.4.refusal.print_running.state: printing
actions.5.action: recover_home_xy
actions.5.allowed: false
actions.5.refusal.print_running.state: printing
actions.6.action: recover_home_z
actions.6.allowed: false
actions.6.refusal.print_running.state: printing
last_print: null
paused_print: null
position: null
state: printing
temperatures.bed.actual_c: 59.5
temperatures.bed.target_c: 60.0
temperatures.tools.0.actual_c: 209.5
temperatures.tools.0.target_c: 210.0
temperatures.tools.0.tool: 0
z_home.sweeps_bed: false
z_home.x: 100.0
z_home.y: 100.0
z_trust.trusted_since: TIMESTAMP
```

### recover_lift

Lift the nozzle off the part. A lift needs nothing but a printer no print is
running on; while one runs it is refused `print_running`.

```console
$ printobserver recover-lift --mm 5 --actor operator --reason "free the nozzle from the part"
action.action: recover_lift
action.mm: 5.0
decision.rejected.print_running.state: printing
detail: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
events.0.id: ID
events.0.kind: recovery_requested
events.0.payload.action.action: recover_lift
events.0.payload.action.mm: 5.0
events.0.payload.actor: operator
events.0.payload.reason: free the nozzle from the part
events.0.received_at: TIMESTAMP
events.0.source: operator
events.1.id: ID
events.1.kind: recovery_rejected
events.1.payload.action.action: recover_lift
events.1.payload.action.mm: 5.0
events.1.payload.actor: operator
events.1.payload.reason: free the nozzle from the part
events.1.payload.rejection.print_running.state: printing
events.1.received_at: TIMESTAMP
events.1.source: operator
the supervisor refused this recovery: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
```

### recover_cool

Turn every heater off.

```console
$ printobserver recover-cool --actor operator --reason "the part is free"
action.action: recover_cool
decision.rejected.print_running.state: printing
detail: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
events.0.id: ID
events.0.kind: recovery_requested
events.0.payload.action.action: recover_cool
events.0.payload.actor: operator
events.0.payload.reason: the part is free
events.0.received_at: TIMESTAMP
events.0.source: operator
events.1.id: ID
events.1.kind: recovery_rejected
events.1.payload.action.action: recover_cool
events.1.payload.actor: operator
events.1.payload.reason: the part is free
events.1.payload.rejection.print_running.state: printing
events.1.received_at: TIMESTAMP
events.1.source: operator
the supervisor refused this recovery: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
```

### recover_fan

Run the part fan to cool the part.

```console
$ printobserver recover-fan --percent 100 --actor operator --reason "cool the part before taking it off"
action.action: recover_fan
action.percent: 100.0
decision.rejected.print_running.state: printing
detail: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
events.0.id: ID
events.0.kind: recovery_requested
events.0.payload.action.action: recover_fan
events.0.payload.action.percent: 100.0
events.0.payload.actor: operator
events.0.payload.reason: cool the part before taking it off
events.0.received_at: TIMESTAMP
events.0.source: operator
events.1.id: ID
events.1.kind: recovery_rejected
events.1.payload.action.action: recover_fan
events.1.payload.action.percent: 100.0
events.1.payload.actor: operator
events.1.payload.reason: cool the part before taking it off
events.1.payload.rejection.print_running.state: printing
events.1.received_at: TIMESTAMP
events.1.source: operator
the supervisor refused this recovery: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
```

### recover_heat

Heat the nozzle to soften what holds it. With Z untrusted it is refused
`z_untrusted`, and below the margin over the part `insufficient_clearance`;
the operator's `--clearance-asserted true` stands in for the measured
clearance once Z is trusted.

```console
$ printobserver recover-heat --tool 0 --target-c 180 --clearance-asserted true --actor operator --reason "soften the blob on the nozzle"
action.action: recover_heat
action.clearance_asserted: true
action.target_c: 180.0
action.tool: 0
decision.rejected.print_running.state: printing
detail: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
events.0.id: ID
events.0.kind: recovery_requested
events.0.payload.action.action: recover_heat
events.0.payload.action.clearance_asserted: true
events.0.payload.action.target_c: 180.0
events.0.payload.action.tool: 0
events.0.payload.actor: operator
events.0.payload.reason: soften the blob on the nozzle
events.0.received_at: TIMESTAMP
events.0.source: operator
events.1.id: ID
events.1.kind: recovery_rejected
events.1.payload.action.action: recover_heat
events.1.payload.action.clearance_asserted: true
events.1.payload.action.target_c: 180.0
events.1.payload.action.tool: 0
events.1.payload.actor: operator
events.1.payload.reason: soften the blob on the nozzle
events.1.payload.rejection.print_running.state: printing
events.1.received_at: TIMESTAMP
events.1.source: operator
the supervisor refused this recovery: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
```

### recover_park

Move the head out of the way.

```console
$ printobserver recover-park --clearance-asserted true --actor operator --reason "reach the part"
action.action: recover_park
action.clearance_asserted: true
decision.rejected.print_running.state: printing
detail: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
events.0.id: ID
events.0.kind: recovery_requested
events.0.payload.action.action: recover_park
events.0.payload.action.clearance_asserted: true
events.0.payload.actor: operator
events.0.payload.reason: reach the part
events.0.received_at: TIMESTAMP
events.0.source: operator
events.1.id: ID
events.1.kind: recovery_rejected
events.1.payload.action.action: recover_park
events.1.payload.action.clearance_asserted: true
events.1.payload.actor: operator
events.1.payload.reason: reach the part
events.1.payload.rejection.print_running.state: printing
events.1.received_at: TIMESTAMP
events.1.source: operator
the supervisor refused this recovery: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
```

### recover_home_xy

Home X and Y.

```console
$ printobserver recover-home-xy --clearance-asserted true --actor operator --reason "find X and Y again"
action.action: recover_home_xy
action.clearance_asserted: true
decision.rejected.print_running.state: printing
detail: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
events.0.id: ID
events.0.kind: recovery_requested
events.0.payload.action.action: recover_home_xy
events.0.payload.action.clearance_asserted: true
events.0.payload.actor: operator
events.0.payload.reason: find X and Y again
events.0.received_at: TIMESTAMP
events.0.source: operator
events.1.id: ID
events.1.kind: recovery_rejected
events.1.payload.action.action: recover_home_xy
events.1.payload.action.clearance_asserted: true
events.1.payload.actor: operator
events.1.payload.reason: find X and Y again
events.1.payload.rejection.print_running.state: printing
events.1.received_at: TIMESTAMP
events.1.source: operator
the supervisor refused this recovery: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
```

### recover_home_z

Home Z once the bed is clear, which is what lets Z be trusted again; without
`--bed-clear-asserted true` it is refused `assertion_required`.

```console
$ printobserver recover-home-z --bed-clear-asserted true --actor operator --reason "the part is off the bed"
action.action: recover_home_z
action.bed_clear_asserted: true
decision.rejected.print_running.state: printing
detail: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
events.0.id: ID
events.0.kind: recovery_requested
events.0.payload.action.action: recover_home_z
events.0.payload.action.bed_clear_asserted: true
events.0.payload.actor: operator
events.0.payload.reason: the part is off the bed
events.0.received_at: TIMESTAMP
events.0.source: operator
events.1.id: ID
events.1.kind: recovery_rejected
events.1.payload.action.action: recover_home_z
events.1.payload.action.bed_clear_asserted: true
events.1.payload.actor: operator
events.1.payload.reason: the part is off the bed
events.1.payload.rejection.print_running.state: printing
events.1.received_at: TIMESTAMP
events.1.source: operator
the supervisor refused this recovery: the printer is Printing, and nothing may move it under a running print; pause or cancel the print first
```

### bed_clear

Say once that the bed is clear, as the operator, after taking a part off it.
Until the next print starts, a Z home is decided as though it carried
`--bed-clear-asserted true` and a heat, a park and an XY home as though they
carried `--clearance-asserted true`, each naming the word in its events; the
agent's word is refused.

```console
$ printobserver bed-clear --actor operator --reason "the cancelled print is off the bed"
detail: recorded: until the next print starts, a Z home is decided as though it asserted the bed clear, and a heat, a park and an XY home as though they asserted the nozzle clear of the part, wherever the operator's word counts
event.id: ID
event.kind: bed_clear_asserted
event.payload.actor: operator
event.payload.reason: the cancelled print is off the bed
event.received_at: TIMESTAMP
event.source: operator
```

### recheck_camera

Judge the print's camera again, at once, on a fresh frame, as the operator
after nudging the camera or clearing what stood in front of it. The view is
judged against the correction in force and the first-layer alignment again, a
verdict an earlier frame latched included; nothing is sent to the printer.
`image_kind` and `image_fallback` say which image a check would be shown of the
frame and why. A supervision turn handed its event's image is allowed none, as
it is allowed no look.

```console
$ printobserver recheck-camera --print-id PRINT_ID --actor operator --reason "the camera was nudged"
alignment.verdict: unavailable
frame_path: STATE_DIR/images/4f/4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4
image_fallback.code: no_calibration
image_fallback.message: no camera calibration is configured
image_kind: whole_frame
view_correction: null
```

### check_camera

Check the camera on the empty sheet, as the operator, before a print: one
fresh look, judged against the calibration at the bed's height, which the
printer reads back with `M114` while idle. `aligned` carries the correction a
print started naming the check's `id` as its manifest's `camera_check` is drawn
through from its first check; `not_aligned` is a calibration run owed;
`unavailable` says why the camera, or the frame, could not show it. This
server configures no calibration, so the frame is kept and nothing is judged.

```console
$ printobserver check-camera --sheet smooth-pei --bed-z-mm 30
bed_z_mm: 30.0
checked_at: TIMESTAMP
frame.id: ID
frame.sha256: 4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4
id: ID
image_path: STATE_DIR/images/4f/4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4
landmarks_moved: null
message: The camera cannot be checked: no calibration is configured for this camera; deploy this printer's calibration in the server's `[camera] calibration`, or run a calibration to create one, then check again.
offset_limit_px: 10.0
offset_px: null
residual_limit_px: 5.0
residual_px: null
sheet: smooth-pei
unavailable_reason: no_calibration
unjudgeable_cause: null
verdict: unavailable
```

### check_harness

Ask, as the operator, whether the supervising agent's harness can run a turn
right now, exactly as the server runs one: its own status command, with the
sign-in kept under the state directory, then one minimal turn. Nothing is sent
to the printer. `ready` is true only when that turn answered; otherwise
`reason` says why and `next_step` what to do — `printobserver sign-in` when a
sign-in would fix it. A client's preflight runs it before starting a print.
This supervisor has no harness on its path, so the turn could not run.

```console
$ printobserver check-harness
harness: claude-code
next_step: Check that the claude-code harness is installed where this server's PATH finds it, then run `printobserver check-harness` again.
ready: false
reason: The claude-code harness could not run its check turn: its program was not found.
signed_in: unknown
turn: failed
```

### check_detector

Ask, as the operator, whether the failure detector's record is being read,
with no print running. The printer is the configured one, the one Obico's
webhook named, or the one printer Obico lists; its record is read for the
answer. `ready` is true only when that read succeeded; otherwise `reason` says
why and `next_step` what to do. A client's preflight runs it before starting a
print. This supervisor configures no Obico API, so nothing is read.

```console
$ printobserver check-detector
next_step: Write url and access_token under [obico] in this server's configuration, naming Obico's own address and an access token of its user, and restart the server.
printer_id: null
printer_source: none
ready: false
reason: No Obico API is configured, so the failure detector's record is never read.
```

## Supervising from outside

**Every frame you take is `printobserver look`, with no `--print-id`.** Never
name the print in a look, not even with the print's identifier in front of you:
a look naming the print is printobserver's agent's, and takes the event it is
owed.

You supervise a print from outside when you started it, or were asked to watch
it, and follow it with `printobserver watch` beside printobserver's own agent.
You are there to catch what that agent misses, so its verdict is one opinion
and is no substitute for a frame of your own: "still clean" in the watch is
never a reason to skip one.

At each of these points of the print you must take a frame yourself and open
it:

- its first layer;
- the first layer that prints an overhang;
- the first layer that prints support;
- the end of the print, its last layer.

Each point is a look of its own, even when two of them fall on the same layer
or a moment apart: a frame taken for one point does not stand for another.

**Find the points from the context.** `printobserver context --print-id
PRINT_ID` answers the slicer's plan at the job's position: `slicer.layer` is
the layer being printed, counting the first as 1; `slicer.types` what that
layer lays material as; `slicer.z_mm` its height and `slicer.final_z_mm` the
height of the last layer; and `slicer.minutes_left` the slicer's own estimate
of the time left. The first layer whose `slicer.types` names `Overhang
perimeter` is the first overhang layer; the first naming `Support material` is
the first support layer, which is the first layer itself when support stands
on the bed; the layer whose `slicer.z_mm` is `slicer.final_z_mm` is the last.

Here the print is on its first layer, which lays support from the bed, so it is
the first support layer as well:

```console
$ printobserver context --print-id PRINT_ID
context.slicer.final_z_mm: 142.0
context.slicer.layer: 1
context.slicer.minutes_left: 149
context.slicer.types.0: Skirt/Brim
context.slicer.types.1: Support material
context.slicer.types.2: Perimeter
context.slicer.types.3: External perimeter
context.slicer.types.4: Solid infill
context.slicer.z_mm: 0.2
```

And later on the first layer that prints an overhang:

```console
$ printobserver context --print-id PRINT_ID
context.slicer.final_z_mm: 142.0
context.slicer.layer: 60
context.slicer.minutes_left: 135
context.slicer.types.0: Perimeter
context.slicer.types.1: External perimeter
context.slicer.types.2: Solid infill
context.slicer.types.3: Internal infill
context.slicer.types.4: Overhang perimeter
context.slicer.z_mm: 9.0
```

**Take the frame with no print named.** `printobserver look` with no
`--print-id` is a look at the printer: it takes a frame now and keeps it,
belonging to no print, and it waits on nothing printobserver's agent is owed,
so it never takes an event meant for that agent. A look naming the print is
that agent's to take and would take such an event from it, so it is never
yours. Open the image at the `image_path` the look answers and judge it
yourself: the whole frame over a close-up of the sheet's edges and clips, and
under that each of the sheet's corners the frame shows, where its clips stand,
enlarged at least four times: look at each corner close for a strand, however pale.
`printobserver image --image-id` with the frame's `frame.id` names the frame
as the camera gave it.

```console
$ printobserver look
event.kind: camera_look
frame.id: ID
frame.sha256: 4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4
image_fallback.code: no_print
image_fallback.message: no print is named, so there is no planned toolpath to draw on it
image_kind: whole_frame
image_note: the whole camera frame, scaled to fit 1280x720 and uncropped, because no print is named, so there is no planned toolpath to draw on it, as panel 1; panel 2 under it is a close-up of the sheet's edges and clips at twice that scale, cut from the full frame, each edge unrolled into a strip named by the way it faces, outside up and sheet down; panel 3 under that is each of the sheet's corners the frame shows, where its clips stand, as the frame shows it at four times panel 1's scale or more, cut from the full frame: a strand by a clip, however pale, is a band with edges running along the rim there, and is debris; the sheet's logo, holes and glare make no such band; the sheet's whole outline was not found in it, so sheet a part could sit on is hidden, and this frame cannot show the bed clear; nothing in panel 1 is dimmed
image_path: STATE_DIR/check-images/4f-4fb7391211aa906944b682445355b3475d85aba2de73df3cb2dca29a13957dc4-1280x720-undimmed-sheet-edges.jpg
```

Asking for nothing is the outcome of a frame that shows nothing wrong. What a
frame shows wrong is the operator's to act on, under the same intervention
policy as every other action.
