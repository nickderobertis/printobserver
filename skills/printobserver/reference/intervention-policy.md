# The intervention policy

What may be asked for, what happens when it may not, and what happens to a
change that was only meant to stand for a while. This document covers where the
bounds come from, what a rejection carries, why the spool ledger refused a
command, how a bounded intervention is restored, what expiry does when no prior value was available, what happens
to a print the detector paused, who may command the spool ledger, the filament
check a start is held to, the material and sheet a start is held to, what
marks a spool unverified, and what clears each mark, planned and
unplanned filament changes, stops the printer makes by itself, what a resume
puts back and the check before one, the chamber and the heatbreak, a setting the
operator keeps, the agent's correction limits and the one rule for
speed and temperature, and a finding the server measured.

Every claim here is stated against the thing it describes: the fields a
rejection carries are the fields the contracts' rejection type declares, the
source named for the bounds is the file the server reads them from, and the
restoration and expiry behaviours each name the journey that asserts them. A
check reads all four beside the tree; the detector's pause names its journeys
too.

## Where the bounds come from

Two things are intersected, and they are never confused with each other.

**The operator's safety envelope** is server configuration. The server reads it
from its own configuration file in `crates/printobserver-server/src/config.rs`,
which refuses to start on an envelope that admits nothing. It declares three
things: the range each adjustable may be set to, the actions each actor class
may request at all, and the minimum interval between two agent actions that
change the machine. Acknowledging a failure changes nothing there, whatever its
disposition — `stop` included, which records that the print should stop and
cancels nothing — so an acknowledgement neither waits on that interval nor
starts it again. An adjustment asked for while the print is paused does not
wait on it either, because nothing it does can show until the print moves. Nor
does a pause: it is how the agent stops a print going wrong, on the image in
hand, and an agent granted no resume cannot flap a print by pausing it, so a
pause is never held back, though it starts the interval again. Resuming and
cancelling still wait on it.

**The print's manifest** is attached when a print is started and may be replaced
while it runs. A manifest may only ever *narrow*. An adjustable it names
narrower than the envelope takes the manifest's range; one it names wider is
narrowed to the envelope's, and that narrowing is recorded on the print so
nobody has to wonder later which bound applied; one it is silent about takes the
envelope's, because inheriting the envelope is what silence means. An adjustable
the *envelope* does not name is no bound at all — it is not one this printer has,
and a request for it is refused as such rather than acquiring a bound from
nowhere.

What comes out is the **effective bounds**, and that is what a context read
reports, so an actor can see its own limits before it asks rather than by being
refused. The plausibility ranges the contracts declare for what a printer may
*report* are a different contract entirely, orders of magnitude wider, and the
two are never intersected, compared or substituted for one another.

## What a rejection carries

A rejection is an answer rather than a transport failure: the body is the same
action record every accepted request answers with, carrying the decision the
policy took. Each reason is a distinct variant, so a consumer distinguishes them
by matching rather than by reading a message, and each carries exactly what a
second, acceptable request would be composed from.

- `out_of_bounds` — the value is outside the range allowed. It carries
  `adjustable`, `requested` and `allowed`, which is the whole of what is needed
  to ask again inside the range.
- `actor_may_not_request` — this actor class may not ask for this action at all.
  It carries `actor_class` and `action`. Asking again will not help; this is a
  configuration decision.
- `no_active_print` — there is no active print to act on. It carries nothing,
  because there is nothing to narrow.
- `invalid_from_state` — the printer is not in a state this action is valid
  from. It carries `state`.
- `min_interval_not_elapsed` — the agent's minimum interval has not passed. It
  carries `interval_s` and `since_last_s`, so the caller knows how long to wait.
- `unsupported_adjustable` — the adjustable is not one this printer has. It
  carries `adjustable`.

One more refuses the agent alone:

- `held_by_operator` — the operator keeps this setting for the print. It carries
  `adjustable`. Asking again will not help until the operator releases it; "A
  setting the operator keeps" below says what a hold reaches.

Three more refuse an operator's close of a print record left open, each
because the record might still be live:

- `print_already_ended` — the record has already ended. It carries nothing,
  and the record keeps the end it has.
- `print_still_active` — the printer shows a job of the record's file
  printing, paused or cancelling. It carries `state`. A printer that cannot be
  read refuses nothing, because a record left open is most often left by a
  printer that is off.
- `intervention_still_active` — an adjustment of the print has neither expired
  nor been restored. It carries `intervention_id`.

One more refuses a pause, a resume and every adjustment, to every actor, while
the printer waits at a change the print's G-code plans:

- `planned_change_waiting` — the printer is waiting at a planned colour change
  or pause for a person to finish it on the printer. It carries
  `change_index`, `layer`, `z_mm` and `color`, the colour to load or null.
  The index counts from 0; the context's events number that change from 1
  instead, as a person does, as they number every planned change.
  Nothing composes an acceptable request until the print carries on; a cancel
  and every spool command are not refused for it.

Five more belong to a stop the printer made by itself, or to a pause already
under way. "Stops the printer makes by itself" below says when each applies:

- `printer_stop_waiting` — the printer stopped the print by itself and waits at
  its own screen. It refuses a pause and every adjustment, to every actor. It
  carries `stop_event_id`, the event that recorded the stop, `cause` and
  `since`. A cancel is not refused for it.
- `pause_already_pending` — OctoPrint already says the print is pausing or
  paused, so no second pause was sent. It carries nothing.
- `continue_at_printer` — the printer's own screen holds the stop, so a resume
  sent from here would only queue behind it. It carries `stop_event_id`, and a
  `message` giving the steps at the printer, in order.
- `pause_state_changing` — OctoPrint is still pausing or already resuming,
  and nothing was sent. It carries `state`, which says which of the two, and a
  `message` saying what to wait for.
- `resume_not_approved` — OctoPrint holds a stopped print, and the operator's
  resume did not say a person approved it. It carries `stop_event_id`. Ask
  again once a person has, saying so.

Two more refuse a resume:

- `print_not_resumable` — a recovery action was executed while the print was
  paused. The head moved, and the printer restores no position on resume, so
  the rest of the layer would print at the wrong height. It carries
  `recovery_event_id`, the recovery's own executed event that made it so. Cancel
  the print instead.
- `nozzle_not_ready` — an operator's resume of a print whose nozzle is cold,
  under a pause the firmware is not known to hold itself: nothing would warm
  the nozzle before the head moves, and nobody here knows the head is clear of
  the part. Nothing is sent and the print stays paused. It carries `nozzle_c`,
  what the nozzle reads, `target_c`, the target the print starts again with —
  each null when not known — and a `message` saying, in order, to look at the
  printer, see that the nozzle is clear of the part, warm it, purge, and ask
  again. "The check before a resume" below says when it applies.

Four more belong to the filament ledger. The first three refuse a start the
filament check objected to, and the fourth a spool command the ledger could not
carry out:

- `insufficient_filament` — a start was refused because the spool on a tool
  holds less than the print needs and its buffer. It carries `tool`,
  `spool_id`, `spool_name`, `required_g`, `buffer_g` and `remaining_g`, and
  `unverified` — the spool's oldest mark — when the short spool is also in
  doubt, and `segment` when the file plans colour changes and the spool is the
  one meant for that segment.
- `unverified_spool` — a start was refused because the spool on a tool is in
  doubt. It carries `tool`, `spool_id`, `spool_name` and `reason`, the spool's
  oldest mark, and `segment` as `insufficient_filament` does.
- `analysis_unavailable` — a start was refused because OctoPrint had not
  analysed the file when the start's wait elapsed. It carries `file_name` and
  `waited_s`.
- `spool_refused` — a spool command could not be carried out. It carries a
  tagged `cause`, which the next section lists, and a `message` saying what to
  do instead. Act on the cause; the message is for a person.

Three more refuse a start for what it is printed from and on, each described
under "The material and sheet a start is held to":

- `material_refused` — the file was sliced for another material than the spool
  on tool 0, names none, or its settings could not be read. It carries
  `objection`, what the check compared, tagged by its own cause.
- `sheet_refused` — the sheet table does not allow the loaded material on the
  declared sheet. It carries `objection`, what the check compared, tagged by
  its own cause.
- `sheet_not_declared` — the start's manifest declares no sheet. It carries
  nothing, and no override lets it through.
- `camera_check_refused` — the camera check the manifest names is not one
  recorded as finding the camera aligned on the manifest's sheet. It carries
  `camera_check`, the identifier named, and `objection`, saying whether no such
  check is recorded, the check found the camera otherwise, naming what it found,
  or it was made on another sheet, naming both. No override lets it through:
  check the camera on the sheet that is down, and name that check.

The command-line program exits with its rejected status on all of these and prints
the record,
so the reason, the value asked for and the range allowed are in front of
whoever — or whatever — is composing the next request.

## Why the spool ledger refused a command

A spool refusal's cause is tagged by its own `cause` field, and carries what the
next valid request needs:

- `unknown_spool`, `retired_spool` and `not_loaded`, each with the `spool_id`
  named — list the spools, register a new one, or load it first.
- `nothing_to_confirm` and `unknown_tool`, each with the `tool` named.
- `tare_required`, with the `spool_id`: give `remaining_g` rather than a scale
  reading.
- `density_required`, with the `material`, and the `spool_id` when the spool
  exists: give `density_g_cm3`.
- `invalid_adjustment_figure`, with the `field` and the `value` it was given.
- `missing_field`, with the `field`, and `conflicting_fields`, with the
  `fields` only one of which may be given.
- `ledger_refused`: the spools changed while the command was carried out; read
  them again and ask again.

## How a bounded intervention is restored

An adjustment given a duration opens a **bounded intervention**. The supervisor
reads the value the printer was holding for that adjustable *before* the change
and keeps it as the intervention's prior value, and the intervention expires on
the injected clock alone: nothing has to ask it to, and no client has to come
back.

At expiry the prior value goes back, through the same policy the original
request passed and as an action of its own carrying its own reason — so a
restoration that would now be out of bounds is refused and recorded rather than
applied behind the policy's back. An adjustment that supersedes an earlier one
carries the *earlier* one's prior value forward, so restoring still reaches the
value the print started from rather than an intermediate one.

`an_intervention_expires_on_the_clock_alone_and_restores_the_prior_value` in
`crates/printobserver-core/tests/journeys/interventions.rs` is the journey that
asserts it, by advancing the clock and nothing else.

A bounded intervention that runs out while its print is stopped or paused —
or resumed and not yet moving — sends **nothing** to the printer, whatever it
changed: the print starts again as it stopped, such as at 80% and 240 C, which
belong together. Once the file position moves on, each one that ran out is
ended, and what is put back is what stands by then. The resume-restore
journeys in `crates/printobserver-server/tests/journeys/resume_restoring.rs`
drive it through the real server.

If the restoration is refused — by the policy or by the machine — the
intervention is **settled** rather than left active, because the expiry did
happen. It reads back carrying the applied value the printer was left holding
beside the prior value it should have been returned to, so the record says what
the machine is actually holding now. Nothing retries.

## What expiry does when no prior value was available

The printer does not always report a value for the adjustable being changed. A
fan whose percentage the machine does not report, or a heater it reports no
target for, leaves the intervention with **no prior value at all**.

When such an intervention expires, nothing is sent to the machine and the
outcome is recorded as *restore unavailable*. The speed and the part-cooling
fan are the exceptions: `OctoPrint` reports neither, so a bounded speed's prior
value is the speed in force through printobserver before it — 100% when nothing
set one, which is the speed every print starts at — and a bounded part-fan
speed's is the one the print's file sets where the print is, when it sets
one. Writing a plausible default would
be inventing a value nobody observed and then driving a heater to it, which is
the one thing worse than leaving it where it is. The record says the change
expired and that there was nothing to put back, which is what an operator needs
in order to decide.

`an_intervention_with_no_prior_value_restores_nothing_and_says_so` in
`crates/printobserver-core/tests/journeys/interventions.rs` is the journey that
asserts it, and it asserts the machine was asked for nothing as well as the
outcome that was recorded.

## What happens to a print the detector paused

A failure detector that pauses a print reacts faster than any turn, so its
pause is left standing while the agent looks. When the agent asks for an
adjustment while the detector's pause holds the print, the adjustment is
applied at once, and the supervisor then resumes the print **as the system
actor, through the same policy** — twenty seconds after the agent's last such
adjustment, or when its turn ends, whichever comes first — so that two or three
changes reach the print together as it moves again. The agent is not granted
resume and does not need it.

A resume the policy refuses, because the safety envelope does not grant the
system resume, leaves the print paused, and the refusal is in the record like
any other. Once the print has resumed, the detector is told its detection was
handled — for Obico, an acknowledgement through its own API with the overwrite
`FAILED` — which is what re-arms it for the rest of the print; an
acknowledgement it refuses is recorded as a port failure against the
detection's own event. An agent that acknowledges the detection with the
disposition `stop` has decided a person should look, and the pause is then left
alone; so is a print somebody else resumed or cancelled.

`an_adjustment_during_the_turn_resumes_the_print_when_the_turn_ends`,
`an_adjustment_outside_a_turn_resumes_the_print_after_the_grace`,
`acknowledging_stop_leaves_the_pause_for_a_person` and
`a_system_not_granted_resume_leaves_the_print_paused` in
`crates/printobserver-core/tests/journeys/detector_pause.rs` are the journeys
that assert it.

## Who may command the spool ledger

The five spool commands — `register_spool`, `load_spool`, `unload_spool`,
`adjust_spool` and `retire_spool` — are actions of their own kind, granted per
actor class in `[safety.actions]` exactly as a print action is. A command an
actor is not granted is refused `actor_may_not_request` and written into the
printer's history as a `spool_command_rejected`, and a claim to be another
actor, or to be the system, is refused before the grants are asked, as every
request is. The ledger is the printer's rather than one print's, so a
supervision turn's credential reaches all four reads — the spools, one spool,
the printer's history and a filament check — whichever print the turn is about.

The configuration every installer writes grants the operator all five and the
agent none: the agent reads what is loaded and what a file needs, and a person
says which spool is on which tool.

**An installation whose configuration predates the ledger grants the operator
none of them.** Nothing edits an existing configuration, so until the operator
row of `[safety.actions]` names the five, every spool command an operator asks
for is refused `actor_may_not_request`. Add `"register_spool"`,
`"load_spool"`, `"unload_spool"`, `"adjust_spool"` and `"retire_spool"` to that
row of the server's configuration and restart the service.

## The filament check a start is held to

A start the policy accepted is checked against the spools loaded before the
printer is asked anything. For every tool `OctoPrint`'s analysis of the file
says it feeds, the spool loaded there must hold what the print needs — the
analysed length turned into grams by that spool's own diameter and density —
plus a buffer, and its figure must not be in doubt. A tool with no tracked spool
on it is not checked. When a tool holds a tracked spool and the file has no
analysis yet, the start first waits for `OctoPrint`'s, reading the file again
until it appears or the wait runs out: this system works out no estimate of its
own.

The server's `[spools]` table configures it, and every key is optional:

- `preflight` — `refuse`, the default, refuses a start whose loaded spool is
  short, in doubt, or whose file still has no analysis; `warn` lets it go ahead
  and records that it warned; `off` checks nothing.
- `buffer_percent` and `buffer_min_g` — the buffer asked beyond what the print
  needs: that percentage of it, or that many grams, whichever is more. 10 and 5
  by default.
- `analysis_wait_seconds` — how long a start waits for an analysis, 300 by
  default; zero waits not at all.

A negative buffer or wait, or a mode outside the three, refuses the server's
start naming the key.

**A file with planned colour changes.** A single-nozzle print sliced with
`M600` colour changes is fed by one spool per segment between them, so the
spool on tool 0 is checked against segment 0's filament alone, read from the
file's own G-code. The check records every segment with its colour, its
filament, the spool meant for it and what it needs from that spool, under
`segments`; a later segment's spool is the one the start's manifest names for
it in `segment_spools`, which is checked against that segment and refused
naming it. A file planning no change is checked as a whole, as before.

**The override.** An operator who knows better — a spool just weighed, a file
they trust — starts again with `--override-filament-check true`. The start goes
ahead and the check is recorded as `overridden`, with the start's own reason.
Only an operator's override counts; the agent's is ignored, because a turn
starts no print at all.

**What the program says beside a refusal.** The command-line program exits
with its rejected status on a start this check refused and prints the record,
and beside it says what settles the refusal rather than a range to ask inside:
for `insufficient_filament` the spool's name, the tool, what the print needs
plus its buffer against what the spool holds, and its mark when it has one,
then that a spool holding enough can be loaded, this one weighed and corrected
with `adjust-spool`, or the start made again with
`--override-filament-check true`; for `unverified_spool` the spool, the tool and its mark, then weighing it
and `adjust-spool`, or the override; and for `analysis_unavailable` the file and
how long the start waited, then starting again once OctoPrint has analysed the
file, or the override. A spool command the ledger refused is printed beside its
cause and the ledger's own `message`.

## The material and sheet a start is held to

Beside the weight, a start is checked twice more, under the same `[spools]`
mode. **The material:** the `filament_type` the file's own slicer settings name
for tool 0 — read from the end of the file, where `PrusaSlicer` writes them —
must be the material of the spool loaded there, compared trimmed and without
regard to case. A file naming no `filament_type`, or whose settings cannot be
read, is refused like a mismatch, `material_refused`. **The sheet:** the start's
manifest names the build sheet the print goes down on in `sheet`, and the
server's `[sheets.allowed]` table, keyed by that spool's material, must allow
the material on it. Left out, the table allows PLA on `smooth-pei` alone and
PETG on `textured-pei` alone, because PETG can bond to smooth PEI hard enough to
tear it without glue; written, it replaces those whole. A sheet the table does
not allow the material on, a material it has no entry for, and a sheet no entry
lists are each refused, `sheet_refused`, naming what was compared. With no
tracked spool on tool 0 neither is checked.

Each refusal's objection is tagged by its `cause` and carries what was
compared. A material objection is `mismatch` — the `tool`, the `spool`, the
material it is `loaded` with and the material the file was `sliced_for` —
`undeclared`, the same with the `file_name` in place of what it was sliced for,
or `unread`, that with the printer's own `detail`. A sheet objection is
`not_allowed` — the `sheet`, the `material` and the sheets `allowed` —
`unlisted_material`, the sheet and the material, or `unknown_sheet`, those and
the sheets the table does list, `known`.

An operator starts past either with its own override,
`--override-material-check true` or `--override-sheet-check true`, recorded as
`overridden` with the start's own reason, exactly as the filament override is.
A manifest naming no `sheet` is refused `sheet_not_declared` whatever the mode
and whatever is overridden.

Every check a start makes is written into the printer's history as a
`preflight_checked`, and the start's `print_started` carries it. `printobserver
preflight` makes the same check without starting anything, records nothing and
waits for no analysis — which is how to see a start's figures before asking for
it. Each tool carries one `result`, tagged by its `verdict` — `passed`,
`insufficient`, `unverified_spool`, `no_analysis` and `unchecked`, and a start
adds `overridden` and `warned`, which carry the `objection` they let through.
Each carries exactly its evidence: the `spool` by `id` and `name` and its
`remaining_g` wherever a spool is loaded, the `need` — `required_g` and
`buffer_g` — wherever the file's analysis says, and the spool's `marks` where
they are in doubt; `unchecked` carries nothing.

## What marks a spool unverified, and what clears each mark

A spool's figure is always what it held full less every charge against it plus
every correction. Something that could not be charged exactly does not change
that rule; it marks the spool instead, and the mark stays until the command
that settles that doubt clears it. The marks are:

- `uncharged_print` — a print ran on the spool's tool and nothing could be
  charged for it: the file had no analysis and no position was read, or the
  print ended unfinished while nothing was watching.
- `unaccounted_print` — the printer's tallies counted a print of a file nobody
  watched that did not complete, or whose file has no analysis, so what it fed
  is unknown. One that completed, of a file with an analysis, is charged that
  analysis instead.
- `filament_change_unconfirmed` — a filament change was signalled and nobody has
  said which spool is now loaded. The spool was charged up to the position read
  at the signal, and what the tool feeds after it is held as a pending charge
  rather than charged to it.
- `filament_change_unconfirmed_position` — the same, when no position could be
  read at the signal, so the spool was charged only to the last one recorded and
  its figure may be too high.
- `tally_reset` — a file's print tally went down, as a re-upload does, and the
  prints since could not be told from the ones already charged.

What clears which, exactly as the contract's `marks_cleared_by` states it:

- **`adjust-spool` clears every mark.** A correction from a scale reading or a
  remaining figure replaces whatever the doubt was about.
- **A load of another spool onto the tool clears only the outgoing spool's
  `filament_change_unconfirmed`.** It says what is on the tool now, and takes
  every charge held for that tool to the spool loaded; the doubt over a position
  that could not be read stays with the outgoing spool.
- **A load naming the spool already on the tool clears both filament-change
  marks** — `filament_change_unconfirmed` and
  `filament_change_unconfirmed_position` — because it confirms the spool was
  never swapped. It takes the held charges to that spool.

Nothing else clears a mark. A spool in doubt is listed `unverified` in
`spools`' `at_a_glance`, with its oldest mark, and refuses a start
`unverified_spool` while the check is set to refuse.

## Planned and unplanned filament changes

A print's G-code may plan stops: an `M600` colour change, its colour on the
`;COLOR_CHANGE,T<n>,#RRGGBB` line before it, or an `M601` pause. The printer
waits at one for a person, which to everything else looks like a stall.

- **Reached.** When a filament-change signal arrives with the job at a planned
  change, or the job's file position stands at it or just past it, the server
  records one `filament_change_planned_reached` for that change, charges the
  spool on tool 0 up to the change's own offset and writes the
  `filament_change_signalled` that accounts for every change, naming the
  planned change. `Obico` repeats its notification every ten minutes; a repeat
  writes nothing more and starts nothing.
- **While it waits** no supervision turn runs for the print, and a pause, a
  resume and every adjustment are refused `planned_change_waiting` to every
  actor. A cancel and the spool commands are not, so a person can load the
  next colour with `load-spool`, which charges what follows to it.
- **Resumed.** When the position moves past the change the server records one
  `filament_change_planned_resumed` with the camera's frame, and that event is
  the print's next check, at once; the next scheduled check is an interval
  after it, and growth is measured only from frames after it.
- **Unplanned.** A filament change at no planned change — a runout — is handled
  as before: its alert gets a turn, and its `filament_change_signalled` carries
  no `planned_change`. It is also a printer stop of cause `filament_request`,
  described below.

## Stops the printer makes by itself

Some stops are the printer's own, not the file's. Prusa's firmware stops when
its extruder motor stalls: it parks the head and waits at its screen for a
person to purge and press Continue. It asks `OctoPrint` for no pause, so
`OctoPrint` goes on saying `Printing`. A pause asked of `OctoPrint` then waits
in its queue until the person continues, and stops the print again.

- **Reached.** Three things open a printer stop, each recorded once as
  `printer_stop_reached`. Its `cause` is one of three: `extruder_stall`, from the
  printer's own stall line; `filament_request`, an unplanned filament change;
  and `printer_request`, a pause the firmware asked for that nobody here asked
  for and the file does not plan. The event names the G-code `layer`, that
  layer's own `z_mm`, the `nozzle_target_c`, and a `message` saying what to do
  at the printer. The stall line said again, the printer's busy lines and its
  position reports add nothing. A planned change is never a printer stop.
- **While it waits.** No scheduled check runs for the print. Alerts still give
  turns. A pause and every adjustment are refused `printer_stop_waiting` to
  every actor. A cancel is not. The status read and the context carry
  `printer_stop`: `cause`, `since`, `held_by` and `nozzle_heater_off`. It is
  absent when no stop waits.
- **Reminders.** At 10 and at 25 minutes, one `printer_stop_waiting` names the
  stop (`stop_event_id`), its `reminder` (1 or 2), `waited_s`, the nozzle's
  reading `nozzle_c` and `nozzle_heater_off`. Both say to clear the strings off
  the part. The second also says that the printer switches its nozzle heater
  off after about 30 minutes without activity, and that a long stop leaves a
  mark on the part.
- **The nozzle heater.** `nozzle_heater_off` means the printer reports tool 0's
  target at 0 C. It is read only while a stop or a pause is open. No line
  announces the timeout, and a person may switch the heater off too. While it
  is off, a message saying what to do at the printer starts with clearing the
  heater message on the printer's screen and letting the nozzle warm up.
- **Ended.** The stop ends when the job's file position moves on from where it
  stood, or when the print ends. It writes one `printer_stop_ended` carrying
  `stop_event_id`, `waited_s`, `nozzle_heater_off` (whether the heater was off
  at any time during the stop) and a `message` saying how long it waited.
  `OctoPrint` had already sent a few lines as the printer stopped. The position
  moving over those lines does not end the stop, and nor do a busy line, a
  position report, the nozzle warming up, or `OctoPrint` going `Paused` or back
  to `Printing`.
- **A server restarted** during a stop still reports it, sends only the
  reminders not yet sent, and records its end.

A pause asked while `OctoPrint` says `Pausing` or `Paused` is refused
`pause_already_pending` and sent to nobody, with or without a stop.

### Resuming a stopped print

`held_by` says what holds the print. It is `printer_screen` until `OctoPrint`
says `Paused`, and then `octoprint`. That happens when a pause was queued as
the printer stopped, which the firmware runs right after Continue.

- **`printer_screen`.** An operator's resume is refused `continue_at_printer`,
  and nothing is sent. Its message gives the steps at the printer.
- **`octoprint`.** An operator's resume is sent only when it carries
  `user_approved: true`, which says a person looked and chose to carry on. One
  without it is refused `resume_not_approved`. The CLI's form is
  `printobserver resume --user-approved true`. `user_approved` counts only for
  the operator. An ordinary resume, with no printer stop open, does not need it.
- **`Pausing` or `Resuming`.** Nothing is sent. The answer is
  `continue_at_printer` while the printer's screen holds a stop, and
  `pause_state_changing` otherwise.
- **The agent's resume** stays refused, whatever it carries. The `recover-*`
  actions keep their own rules.

printobserver sends no heat for any of this. This was read from Prusa's
firmware 6.8.1 source (`marlin_server.cpp`, `pause.cpp`, `safety_timer.cpp`).
Leaving the stall screen, and resuming the firmware's own pause, both set the
nozzle back to its earlier target, even after the heater timeout, and wait for
it before the head moves.

### Every pause made outside printobserver

A pause printobserver did not make is recorded once as `print_paused`. A pause
asked here, a planned change, an extruder stall and a filament request keep
their own events and never add one.

- **`paused_by`** is always `operator`, by the rule `resumed_by` follows, a pause
  the failure detector made included.
- **`route`** is `printer` when the printer asked its host to pause; `octoprint`
  when the terminal was read throughout and showed it asking for none; and
  `unknown` otherwise.
- **`message`** says it in one sentence, naming the failure detector when its
  alert says it paused the print.

The printer sends the same line whether somebody paused it at its screen or it
paused by itself, so a pause it asks for is recorded beside its
`printer_stop_reached`, cause `printer_request`, and the message says only that
the printer paused. Any other is recorded once it has stood 10 seconds, or as it
ends, so what else would name it can arrive.

### Every resume, and time to move

Every resume of a print is recorded once as `print_resumed`, however it was
made: after a pause that held, after one that never finished (`Pausing` back
to `Printing`), and as a printer stop ends. A planned change's own
`filament_change_planned_resumed` is never one.

- **`resumed_by`** is `operator`, `agent` or `system`. Any resume printobserver
  did not make itself is the operator's.
- **`route`** is `printobserver` for a resume sent here. Otherwise it is
  claimed only as far as something shows it: `printer` when the printer's
  terminal asked its host to resume, or a stop it held at its own screen with
  `OctoPrint` never pausing ended; `octoprint` when a read found `OctoPrint`
  itself resuming the job, or its terminal showed it sending the printer's own
  resume; and `unknown` otherwise.
- **`paused_s`** is how long the print was held, and **`resumed_over`** the
  `reason` and `event_id` of the pause or the printer stop it ended, when one
  was recorded. **`message`** says the same in one sentence for a person.

A resumed print has not carried on yet: `OctoPrint` sends one line of the file,
which moves the file position, and then nothing until the printer has heated up
and moved back over the print. What counts as it moving is:

- after the printer's own pause (`M601`), the `// action:resume` it answers its
  own resume (`M602`) with, which is no second resume and none made at the
  printer;
- when the terminal could not be read at any time since the pause, or the
  printer's own resume was never seen going out, the file position advancing a
  second time;
- otherwise, the file position moving past where it stood.

So after a resume the look and every scheduled check wait until the print counts
as moving, or 3 minutes have passed. An alert still gives a
turn at once, and nothing refuses a pause for this. The context's
`last_resume` states who resumed, `ago_s`, `resumed_over`, and
`file_position_advanced`: whether the print counts as moving since, which says
nothing about where a part is. A server started since a resume states none.

A colour that differs from the frame before is expected exactly at a planned
change: the check after it is quiet when the expected colour is there from the
change's layer up. Anywhere else it is a finding, which the check pauses for,
naming what a person must check.

### What a resume puts back

Read from Prusa's firmware 6.8.1 source and **not tested on a printer**: when
serial data stops for 5 seconds during a print, the firmware ends the print
internally, which clears the chamber's target, returns the chamber fans to
automatic and re-initialises input shaping. Its own pause (`M601`) does not take
that path, and on resume restores the speed, the part fan and the nozzle
itself. So an `OctoPrint` whose pause script sends `M601` should lose nothing,
and one without it should lose all three. Putting back a value that was never
lost changes nothing, so the putting back works either way.

After every `print_resumed`, however it was made, once the print counts as
moving — and, with a printer stop open, once that stop has ended — printobserver
alone sends, as `system`:

- the standing chamber target and fan mode, as `restore-chamber` chooses them,
  except that a fan percentage the agent set, still standing, goes back as it
  was;
- the flow last sent through `OctoPrint` in this print, if any was;
- the speed last sent, if any was, with the nozzle target that belongs to it by
  the speed rule below: a person's own target, still standing, wins, and the
  message says when it does not match the speed; a lower one the agent set,
  still standing, is kept; a material with no entry keeps the target that
  stood. A hotter nozzle goes first and the speed only once the nozzle reads
  within 5 °C of it, and a cooler one after the speed;
- a nozzle target a person or the agent set, still standing, when no speed was
  sent, on its own. One only the file set is not sent: read from the same
  source and not tested on a printer, the printer puts that back itself;
- input shaping, only where the file sets it (`M593`), with the file's values.

What stands is the setting sent last, whoever sent it: a person's change
replaces the file's, and a later line of the file replaces the person's. A
change made on the printer's own screen is not visible here: when nothing was
sent through `OctoPrint` nothing is sent again, so it survives; when both
happened, the one sent through `OctoPrint` is put back. Nothing is sent between
a resume and the print moving, a bounded change that runs out meanwhile
included, and the wait holds up no other resume.

One **`resume_restored`** is written for each resume once its last item is
settled: `resumed_event_id`, and `items`, each with `setting`, `value`,
`source` (`file`, `operator`, `agent`, or `speed_rule` for a nozzle target that
rule gave), `outcome` and any `note`. An `outcome` is only what was seen:

- `sent` once `OctoPrint`'s terminal showed it going out;
- `dropped`, with the reason, once the terminal showed `OctoPrint` dropping it;
- `not_seen`, with the reason, when the terminal showed neither within 5 seconds
  or could not be read: it may have gone out, so check it at the printer;
- `failed`, with the reason, when `OctoPrint` refused it or did not answer.

`moved_on_at` is when the print counted as moving, and the record's `nozzle` and
`chamber` are what each read after it, against its target; a chamber with no
reading since gives `null`. `nozzle_ready_at` is when the nozzle was first read
ready after the resume, by the check's rule below, and is absent when it was not.
Its `message`, one line, names what was put back and what was not seen reaching
the printer — saying when the speed and the nozzle may not match — and, for a
chamber target, the whole command to send it again, naming the "Heated chamber"
setting only where `OctoPrint`'s own words say its profile has none.

These standing settings are **not stored**. After printobserver restarts during
a print, nothing set before the restart is put back, and the check below and
the record each say so and name what to check: the speed, the flow, the
nozzle, the chamber and the fans. A bounded change is stored with its end, and
still ends.

### The check before a resume

`printobserver check-resume` answers for an open print whether it is ready, and
`next_step`: `continue_at_printer` while the printer's screen holds a stop,
`wait` while `OctoPrint` is pausing or resuming, `warm_nozzle_first`, or
`resume`. The nozzle is ready when it reads no more than 5 °C below the target
the print starts again with: the lower of the one held when the print stopped
and the one to be put back. A hotter nozzle is never refused as cold. The
chamber is ready at no more than 4 °C over its standing target, and is only
ever named, never a reason to hold back.

printobserver sends no heat before a resume. An operator's resume of a cold
nozzle under a pause the firmware is not known to hold itself is refused
`nozzle_not_ready` instead, as "What a rejection carries" above says.

The firmware is known to hold its own pause when, in this pause, `M601` was
seen going out and the firmware answered `// action:pause`, and `OctoPrint`'s
`beforePrintResumed` script sends `M602`. Then it reheats the nozzle itself
before the head moves (read from its 6.8.1 source: `resuming_begin` and
`resuming_reheating` in `marlin_server.cpp`), so the resume is sent and its
answer gives the nozzle's temperature and says the printer warms it first.
With the nozzle heater off, every message saying what to do at the printer
starts with clearing the heater message on its screen.

## The chamber and the heatbreak

A printer with an enclosed chamber reports the chamber's temperature and its
heatbreak's in its own temperature reports. Prusa's firmware 6.8.1 writes the
chamber as `C@:41.50` and the heatbreak as `X:50.19/36.00`, its temperature and
its target. `OctoPrint` 1.11.8 parses neither, so printobserver reads both off
`OctoPrint`'s terminal.

- **Readings.** The status read, the recorded observation and a turn's facts
  carry the chamber's and the heatbreak's reading while it is under 60 seconds
  old; an older one is absent rather than stale. A printer that reports neither
  reads as it did. A turn's facts carry `chamber` — `actual_c`, `target_c`,
  `target_sent` and `fan` — and `heatbreak` — `actual_c` and `target_c` —
  beside the frame, every field always written: an actual with no reading in
  the last minute is `null`, which is unknown rather than normal. Only a
  printer that has reported no chamber and has no target for one has no
  `chamber`.
- **What was really sent.** `OctoPrint` drops every `M141` and `M191` while its
  printer profile says the printer has no heated chamber, and with no target
  the printer's automatic chamber fans stay off. So each print keeps its
  standing chamber target and fan mode, each with whether it was really sent
  and whose it was: the file's, printobserver's, or a person's through any
  other command that went through `OctoPrint`. A setting made on the printer's
  own screen is not visible here and is never guessed.
- **Warnings.** One `chamber_heat_warning` per cause until that cause clears,
  each giving the agent a turn at once. `target_not_sent`: the file or an
  actor asked for a chamber target and `OctoPrint` dropped it.
  `chamber_hot`: the chamber read 4 °C or more over its standing target for 5
  minutes; a target `OctoPrint` dropped counts, and the message then says the
  printer never received it. `heatbreak_hot`: the heatbreak read 8 °C or more
  over its own target for 5 minutes. Each carries `cause`, the readings,
  `target_c`, `target_sent` and a `message` naming the fix. A message that
  tells a person to send the target again names `OctoPrint`'s printer profile
  setting "Heated chamber" and gives the whole `printobserver
  restore-chamber` command, with the print's id and a real reason in it. A
  later `chamber_heat_cleared` names the cause that ended. The facts carry the
  standing causes as `heat_warnings`.
- **Acting on it.** `restore_chamber` sends the standing target and fan mode
  again: a person's own where one of theirs went through `OctoPrint` after
  the file's, else the file's target with the fans automatic. It takes no
  value. `set_chamber_fan` holds the fans at a `percent`, bounded by
  `chamber_fan`; with a duration, its expiry puts back the mode that stood
  before it. The target goes through `OctoPrint`'s chamber endpoint, so a
  printer profile with no heated chamber is a `409` refusal rather than
  silence. Each command is recorded as done only once `OctoPrint`'s terminal
  shows it going out; one it shows dropped is recorded as failed with
  `OctoPrint`'s own reason, and changes nothing standing. Both are refused,
  as every adjustment is, while a printer stop waits or a planned change
  waits. A configuration that grants neither refuses both.

- **How a CORE One cools.** With Advanced Filtration, Auto cools the chamber
  with the filtration fan alone, and the two visible chamber fans stand still
  by design: still visible fans are never a fault by themselves. On one
  recorded print those fans at 100% took under 1 °C off the chamber.
- **The fans' speeds.** `OctoPrint` carries no reading of them, so an operator
  gives one with `report_fans`. The newest is kept in memory and is the
  context's `printer_fans`, and in the agent's facts, only while it is under 60
  seconds old. With no reading there, how fast the fans turn is not known, and
  an earlier reading is not the present one: while the chamber reads over its
  target, the turn's facts say so, as the chamber's `fan_speed`. The facts name a
  fan that is given power and does not turn.

Heat that nobody can see is heat nobody can fix. A hot chamber or heatbreak
may explain stringing, curled overhang edges or a scuffed surface; when one
is warned of, putting its cooling back comes before pausing.

## A setting the operator keeps

`hold_setting` keeps one setting of a print as the operator has it: the speed,
the flow, the bed's target, a nozzle's target, the part-cooling fan or the
chamber's fans. While it stands, the agent's request to change that setting is
refused `held_by_operator`. Only the operator holds or releases one.

- **What it never blocks.** A pause, a cancel, anything the operator asks for,
  what a resume puts back, and `restore_chamber`, which sends only what already
  stood.
- **The nozzle beside a speed change.** While a nozzle target is held the
  nozzle does not follow the agent's speed change, and the answer says why.
- **A change still timed.** The agent's timed change of a setting stops being
  timed once the setting is held. The setting stays where it was held until
  somebody changes it or the hold is released, and a release does not start the
  old timer again.
- **How long it lasts.** Until it is released or the print ends, across a
  restart of the server. The next print starts with none.

Each hold and release is a `setting_held` event in the print's history, and the
context lists what is held as `held_settings`, with the value each stands at
where printobserver knows it. A change made on the printer's own screen may not
be seen.

## The agent's correction limits

Beside the envelope's ranges, the agent's own corrections are held to fixed
limits by the policy, whatever it asks, and an operator is not:

- a nozzle target above the print file's own target **where the print is
  now**, or more than `nozzle_below_file_c` (10 C) below it;
- a speed below `feedrate_min` (60%).

Both are `[safety.agent_correction]` in the server's configuration, which names
both or is left out; left out, those defaults apply. The file's target is the
last `M104` or `M109` its own lines set for tool 0 before the job's current
file position, so when the file sets a new one, both nozzle limits move with
it, once the print reaches that line and not before. Part cooling keeps the
envelope's range. A request outside a limit is refused as `out_of_bounds`
carrying the range allowed, and nothing is sent; the bounds an agent's context
reports are already held to these limits, so it can see them before it asks.
While the file's target cannot be read, the agent may set no nozzle target.

`the_agents_nozzle_and_speed_are_held_to_its_limits`,
`the_configuration_table_moves_both_limits`,
`the_nozzle_limits_follow_the_file_position` and
`the_agent_can_correct_on_an_installation_as_shipped` in
`crates/printobserver-server/tests/journeys/agent_correction.rs` are the
journeys that assert it.

## One rule for speed and temperature

When the speed is set through printobserver, by anyone — the agent, an
operator, or a bounded speed expiring — the nozzle follows it by material.
printobserver owns this rule and its table, `crates/printobserver-core/src/nozzle_follow.rs`,
and nothing else holds a copy. For PETG, below the file's target where the print
is: nothing at 90% speed and above, a straight line to 5 C at 80%, then a
straight line to 10 C at 60%, and 10 C below that; rounded to a whole degree.
PETG is the only entry. The material is the one the print's start checked; a
material with no entry, or a print started outside printobserver, is not
followed, and no figure is invented for it.

- **Order.** A speed rise that needs a hotter nozzle sends the nozzle first,
  and the speed only once the nozzle reads within 5 C of its new target. If it
  has not got there within **120 seconds**, the speed is not raised, the nozzle
  goes back to the target it had, and the action is recorded as failed with
  that wait as its reason. A slow-down sends the speed first, then the nozzle.
- **The file's target moves.** While a slow-down stands, a new target the file
  sets takes the drop too, once the print reaches its line.
- **A person's target** is left alone, and each speed change while it stands is
  recorded `left_to_person`, until a person or the file sets another.
- **A lower target the agent set**, still standing, is never raised by a speed
  change: the nozzle goes to the lower of it and the rule's figure. It stands
  until it expires, or until the agent, a person or the file sets another; when
  it expires, the nozzle goes to the rule's figure for the speed in force.

Each speed change that moves the nozzle writes one `nozzle_followed_speed`
(`feedrate_factor`, `material`, `from_c`, `to_c`, `outcome` — `lowered` or
`returned` — and `message`), and so does each the rule declines to follow
(`no_entry`, `left_to_person`). One that leaves the nozzle where the rule
already has it writes none. The action's answer carries the same sentence in
`nozzle`, and says so when the nozzle stays and at what temperature.

What the rule cannot see: a speed sent as a raw `M220` through `OctoPrint`
does not pass through it — it is noticed on `OctoPrint`'s terminal and recorded
`not_followed`, with a message saying the nozzle is still at its old target —
and a speed set on the printer's own screen is not visible to printobserver at
all.

The journeys in `crates/printobserver-server/tests/journeys/speed_and_temperature.rs`
assert each of these.

## A finding the server measured

On every check shown the three-panel image the server measures two things on
the frame against an earlier check's: whether the parts this layer lays have
risen since the newest check frame at least 3 mm lower in the plan, and whether
this layer's walls in view lie on bare sheet where the previous check's frame
had the part. When either finds the print is not going as planned, the turn is
given it first, under its own heading `Measured by the server: not for the eye
to overrule`, apart from and ahead of the image's line. It says which it found
(`the parts have stopped growing` or `the part has moved off its place`), what
was measured, the frame it was measured against by its capture time, and that
nothing the image seems to show overrules it. A check with neither is told
nothing of a finding, and neither is one while the printer's own stop waits:
its firmware has parked the head and lowered the bed off the plan's height,
so the frame cannot be measured against the plan, though `OctoPrint` may still
say `Printing`. Once the stop ends, as the job moves on, every check is measured
and handed its finding again.

One frame alone does not say a part has moved: a dark part in shadow can read as
bare sheet in its place. So when a check's frame measures it moved, the server
waits up to 30 seconds for the head to move on, takes one more frame before the
turn, and measures it against the same earlier check's frame:

- **Both say moved:** the finding stands as above, in that same check.
- **The second shows it in place**, at most 25% of the part's walls reading as
  bare sheet: no such finding is handed, and the server's log says both results.
  A finding that the parts have stopped growing still is.
- **The second settles nothing:** none could be had or measured, or it reads
  between 25% and the 35% that says moved. A finding that the parts have
  stopped growing is handed if there is one. Otherwise the turn is given the
  first measurement under `Measured by the server, unconfirmed: judge the
  picture`. It says it was `measured once and not confirmed`, and why. Look at
  the picture again and judge it by panel 1: pause where bare sheet shows under
  any of its drawn walls clear of the head, or the part stands beside them; with
  plastic under them, however dark, carry on by what else it shows. No answer is refused for it,
  and nothing below applies to it.

While a finding not marked unconfirmed stands for the turn's frame and the print
is printing:

- **An answer is taken** once a pause or cancel asked for in that turn has been
  carried out, that is taken by policy and done by the printer, whatever the
  answer's disposition.
- **An escalating answer is taken** at once, and reaches a person as every
  escalation does, in the print's history.
- **Every other answer is refused**, in the same session, naming the finding
  and the disposition given: `continue`, `watch` and `stop` alike, the first
  time and every time after. A pause or cancel that policy refused, or that the
  printer's server failed, does not count: asking is not enough here.
- **After the third refused answer** the turn ends. Its recorded answer is made
  an escalation by the server, its `why` beginning `printobserver escalated
  this to a person` and naming the finding, so a person is told once.
  printobserver never pauses the print by itself.

`crates/printobserver-oneharness/tests/supervision/measured_finding.rs` drives
every one of these, both findings and each disposition, and the server's
`measured_finding` journeys in
`crates/printobserver-server/tests/journeys/composite_checks.rs` drive both
findings from recorded frames through to the escalation in the print's
history, and a check after the printer's own stop has ended to its finding;
`part_place.rs` beside it drives the second frame to each of its three outcomes;
`recorded_prints.rs` beside it drives an alert at the printer's own stop, over
a recorded frame of the head parked, to no finding.
