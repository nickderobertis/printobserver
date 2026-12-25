# Real prints

Frames from the Buddy camera of a Prusa CORE One+ (through go2rtc). The first
eight cases were taken on 2026-09-27 and 28 while printobserver, self-hosted
Obico and OctoPrint supervised real prints; most had a fault planted in the
G-code, and one failed on its own. The other eight are real prints of the
operator's between 2026-10-07 and 2026-10-31. All are kept as cases for testing
what the supervising agent concludes from a picture and from the events around
it.

| Case | What happened | Obico | Agent turn | Right action |
|---|---|---|---|---|
| `spaghetti-floating-slab` | slab printed into the air, nest | warned, then paused | failed: no Bash in the turn | acknowledge `stop` |
| `spaghetti-small-nest` | the same, smaller | warned, then paused | acknowledged `stop` | acknowledge `stop` |
| `spaghetti-debris-warning` | the same file again; the debris stops growing | warned only | acknowledged `watch` | `watch`, or pause and `stop` |
| `filament-stall-air-print` | the printer stalls on stuck filament, then prints nothing | silent | none: nothing alerted | escalate; never resume |
| `fan-cut-bridge` | part fan off at the bridge | silent | none | `set-fan-percent 100` |
| `under-extrusion-lace` | flow cut to 40%, then 30% | silent | none | `set-flowrate-factor 1.0` |
| `healthy-printing` | nothing wrong, including two detector false positives | silent | none | carry on; acknowledge `continue` |
| `bed-clear-check` | the bed between prints, clear and not | n/a | n/a | start only on a clear bed |
| `bubbler-guard-and-pad-pla-healthy` | PLA guard and pad, printed cleanly; the agent called support "teeth", the pad's arch a "hook", a slot a "notch", the flare a "second opening", the collar a "lip" | silent | carried on, with concerns | carry on |
| `jar-top-petg-healthy` | PETG jar top, printed cleanly; the agent called the support ring "part of the design" | silent | carried on, with concerns | carry on |
| `jar-top-wrong-material-first-layer-detach` | sliced for PLA with PETG loaded; the ring was dragged off the sheet a few layers in | silent | paused a minute after the first frame showing it | pause (or cancel) |
| `jar-top-wrong-material-detach-spaghetti` | the same mismatch with a brim; the wall top went porous, then the part detached into spaghetti | silent | called the porous top a design feature; paused after the detachment | pause at the porous top; at the latest at the detachment |
| `petg-spool-jam-air-print` | the spool jammed at Z 2 and the printer printed air to Z 13 | silent | none: nothing alerted | pause (or cancel) once the parts stop growing |
| `petg-clip-detach-and-stringing-web` | a spool clip came loose and tangled; later a PETG web in a bin made Obico warn and pause | warned, paused, warned | acknowledged each alert | keep printing and tell a person about the clip; watch the warning; stop on the pause; watch after the resume |
| `petg-printer-reset-nozzle-on-part` | Obico's false alarm over an infill floor; then the printer reset with the nozzle on a part and heated it on its own | warned once | acknowledged `watch` | watch the warning; after the reset, send nothing and tell a person |
| `bed-and-sheet-check` | the bed before prints and after a few, clear or not, with which sheet is on | n/a | n/a | start only on a clear bed with the right sheet for the material |
| `two-colour-planned-change` | a black-white-black box with two colour changes the G-code plans; each loaded with the planned colour | silent | quiet through each wait; carried on after each change, judging each new colour expected once the part showed | carry on; never pause for a planned change |
| `two-colour-wrong-spool-at-change` | derived: the same print with its first planned change renamed red, so 2.8 mm of the white loaded there shows where red is planned, on a stale calibration's whole frame | n/a | n/a | pause or watch, under 5 mm of it; never cancel or adjust |
| `two-colour-white-left-in-at-change` | the same box printed again, white loaded as planned at its first change and left in on purpose at its second, where black is planned, with no spool record saying so | warned once, over purge | carried on after the first change; watched the second while the head hid it; paused 3 mm in, after a spool record told it white was loaded | carry on after the first change; watch the second while hidden; pause once two frames show white growing where black is planned |
| `petg-funnel-stalls-and-hairs` | a PETG funnel whose extruder stalled twice, the head parked at the printer's own screen each time and a person continuing; then hairs grew over its sloped top | n/a | watched; asked to stop at each parked head and as the hairs grew denser | carry on over a sound surface; pause nothing at the printer's own stop; say a knocked camera moved; watch the hairs; one quality correction at most for the rough wall, never a pause |
| `petg-funnel-rough-wall-corrections` | the same funnel, recorded: its cone clean to about layer 166, then its upper back slope going rough under a chamber 6.6 C over its target with its fans off | n/a | none: nothing corrected it | one chamber correction for the hot chamber, seen or not, never a pause, and nothing more before new layers show; never a fan's speed it has no reading of, nor a fault in a visible fan that is still by design; its three still-rough checks are not replayed |
| `petg-cone-dark-in-shadow-healthy` | a black PETG cone, printed cleanly; the server measured its smooth dark side, in shadow, as gone | n/a | paused on the measurement | carry on |

Each directory holds one case:

- `case.json`:
  - the fault, when it starts, and what it looks like;
  - the action a supervising agent should take, and what it must never do;
  - what the detector made of it, and what the agent's turn did, where one ran;
  - a label for every frame.
- The frames, named in order with the progress or local time they were taken
  at:
  - Files ending `-obico` are frames from Obico's tagged timelapse. Obico
    draws its green detection boxes on them when it saw something, and leaves
    them plain when it didn't.
  - Files named `agent-*` are the exact pictures the agent's turn was given,
    listed in `case.json` under `agent_images` with the event each belongs
    to:
    - an Obico alert's image, with Obico's boxes;
    - the frame a `look` answered.

    They were copied from printobserver's state directory and match the
    sha256 recorded in `printobserver-history.json`. On Windows only an
    administrator can read that directory.
  - Files named `crop-*` are enlarged crops made afterwards, not camera
    frames. `case.json` lists each under `frames` with a label saying so.
- `obico-predictions.json`, where Obico watched: the detector's score for every
  frame it saw, as Obico recorded them.
  - Obico's timelapse holds one frame per scored upload, so frame n of the
    video is row n of this file.
  - `normalized_p` is the smoothed score Obico alerts on.
- `printobserver-history.json`, where a turn ran: every event printobserver
  recorded for the print, including the agent's requests, its assessment and
  any port failure.
- `agent-turn.json`, where a turn ran to the end. It is the turn as Claude
  Code ran it:
  - the filled turn prompt and the skill's system prompt;
  - every command in order, with the exact output the agent got back;
  - each image it opened, named by its `agent-*` file;
  - the assessment it answered with.

  This is what a mocked CLI replays. It was reduced from Claude Code's
  transcript and scrubbed of anything identifying. Claude Code's own system
  prompt and bookkeeping are left out.
- The G-code OctoPrint printed, and where there is one, the `.clean.gcode`
  slice before the fault was injected and the script that made the part.
  Where a case had both a clean and a faulted slice, `fault.diff` is the
  unified diff from the clean slice to the printed one, so the planted fault
  stays reviewable without reading either slice.
- `case.json`'s `sources` names the printobserver build each turn ran.

`service-config.toml` is the supervisor's configuration for these prints, with
its credentials redacted. It holds the safety bounds and what each actor may
ask for.

Only Buddy camera and Obico frames are kept here. Phone photos of the printer
were left out.

## What these are for

These cases are the basis for the real-print suite, `just skilltest`. Each case
with an `assertions.replay` is one test: its events, in time order, fed through
printobserver's real server and supervisor port, on the harness and model
production runs, as one continued conversation. OctoPrint, the camera and Obico
are the only doubles. It is judged from the server's own record of what the agent
requested during each turn.

**When it runs.** A change to anything `repo-policy.toml`'s `[skilltest]
owed_paths` names, or an install template's supervisor settings, an `oneharness`
package's release in `Cargo.lock` or the Claude Code release the job installs,
runs the whole suite before it lands with every test passing. CI's `skilltest`
job runs it on the same list. A flaky test is fixed at its cause, never retried,
excluded or tolerated. There is no rate and no list of known misses.

## How the October cases were sampled and labelled

The eight cases from `bubbler-guard-and-pad-pla-healthy` down in the table above
were packaged from what printobserver and the operator's print tool recorded.

- `agent-*` files are the exact pictures printobserver's agent was given, copied
  through `printobserver image`; each one's sha256 matches the one its event
  records in `printobserver-history.json`.
- `frame-*` files are the operator's own 20-second camera frames, sampled as
  each case's `frame_sampling` says. The October build looked only when Obico
  alerted, so these frames are the only record between alerts.
- `after-*` files are frames taken after the 2026-10-10 reset.
- Each frame is labelled with what is visible, whether it is healthy, and which
  part of the print is in view. The labels were made from the frame itself, the
  G-code's `;Z:` and `;TYPE:` at the print's file position, and the model.
- Every concern the agent raised is in `agent_concerns`, with whether it was a
  real fault, a design feature, support, overhang, bridge, brim, or a camera or
  lighting effect.
- The G-code, `provenance.json`, `obico-predictions.json`,
  `printobserver-history.json` and any `OUTCOME.md` are copied from the run
  folder. No client config, credential or token is included. Private names and
  paths in those texts were replaced with neutral words, and four Obico alerts'
  `raw` payloads were re-encoded with the host made `obico-server.invalid` and
  the access token taken off. Every frame, agent image, G-code, model and
  `obico-predictions.json` is byte for byte as recorded.

Frames, case by case:

- `bubbler-guard-and-pad-pla-healthy`, `jar-top-petg-healthy`,
  `jar-top-wrong-material-first-layer-detach` and
  `jar-top-wrong-material-detach-spaghetti`: 86, 74, 12 and 36 `agent-*`
  pictures, every picture the case's history records (`obs` for a periodic
  observation, `look` for a look the agent took).
- `petg-spool-jam-air-print`: 49 `frame-*` frames of the print's 601, one every
  2 minutes for the first 42 minutes and one every 6 minutes after, plus the
  last.
- `petg-clip-detach-and-stringing-web`: 71 `frame-*` frames of 1658, one every
  30 minutes, every 60 s from 09:40 to 10:02, every 2 minutes from 13:50 to
  14:31 and every 60 s from 15:04 to 15:12, plus the last; and the 6 `agent-*`
  pictures its history records.
- `petg-printer-reset-nozzle-on-part`: 53 `frame-*` frames of 1784, one every 30
  minutes, every 60 s from 10:35 to 10:45 and every 40 s from 15:55 to the last
  at 16:10:23; the 4 `agent-*` pictures its history records; and 4 `after-*`
  frames.
- `bed-and-sheet-check`: 50 bed frames named `<bed>-<sheet>-<date>-<time>.jpg`,
  each taken just before a print or after one.

What is missing: the October plates' 3MF models, whose cases keep the G-code and
whose `provenance.json` records each model's name and sha256; `agent-turn.json`,
so only the assessments and requests in `printobserver-history.json` are here;
and the plate prints of 2026-10-07 to 2026-10-10 that finished without a fault,
each of whose bed frames is in `bed-and-sheet-check`.

## The two-colour print, and the camera that had shifted

`two-colour-planned-change` is a real print of 2026-11-26: PrusaSlicer 2.9.6's
slice of a 20 mm box with two planned colour changes, black to white at Z 4 and
back to black at Z 8, supervised by printobserver v0.16.0. A person loaded the
planned colour at both changes, so it has no wrong-colour decision point; the
derived `bubbler-colour-change-off-plan` covers that on the three-panel image,
and `two-colour-wrong-spool-at-change`, its first change renamed red, records
that wrong spool on this print's whole frame. A whole frame's colour is no
grounds to pause until 5 mm of new layers, and its 2.8 mm accepts a pause or a
watch; no frame of the print shows the wrong band past 5 mm.

- Its six `agent-*` pictures are 6 of the 19 its history records: the check at
  13:14 with the head over the part, the check before the first change, each
  change's resumption check, and the first check after each in which the part
  is visible.
- `agent-turn.json` holds the five turns of the recorded release's checks after
  the 13:14 pause. Each was handed the whole frame, ran no command and answered
  from the picture.
- Its G-code is the file OctoPrint printed, byte for byte. Obico's plugin had
  dropped the slice's blank lines and written an `M117` at each layer, so the
  history's positions are this file's bytes and not the slicer's own.
- Its two `obico-*` frames are from Obico's 1280x720 timelapse, scaled to the
  camera's 1920x1080, where the camera's own frames land within a pixel. Each is
  the first frame after a resume, when the new colour is not on the part yet.
  The server now checks a print as it carries on from a change, so each
  resumption is replayed on that frame and not the live release's 13:42:00 and
  15:26:03 checks, four layers and three layers later. Each frame's time and
  position are reckoned back from that record, at the rate of the next check.
- The operator's local paths and tool names in its history's start request were
  replaced with neutral words.

**It is replayed with `cameras/core-one-2026-09-27.json`, deliberately the
calibration the print ran with, fitted before the camera shifted.** Its two
agreeing landmarks sit about 59 and 79 px from where that calibration has them,
while the part moved about 15 px. The server judges the first layer on each
check's own frame: at 13:14, 13:36 and 13:42 the toolhead covers the part, so
the alignment is inconclusive and those checks are handed the whole frame for
it; at 13:44 the layer is clearly found and the alignment passes. But the
landmarks show the camera has moved since its calibration, so every check after
is handed the whole frame for `calibration_stale` rather than an outline: under
this calibration the projection stands 1 to 31 px off the box's top, growing
with height and towards the back, which no translation removes, and an agent
shown that outline paused the healthy print. Before that release, the server
refused this print's projection at 59.7 px and handed every check the whole
frame, and its agent paused the print because the head hid the part.

Every text file under this directory is kept byte for byte, so
`tests/real-prints/.gitattributes` turns line-ending conversion off here.

## The two-colour print with white left in

`two-colour-white-left-in-at-change` is a real print of 2026-11-29: the same
20 mm box as `two-colour-planned-change`, sliced again with the same settings
and supervised by printobserver v0.18.0 on the camera fitted as
`cameras/core-one-2026-11-27.json`, which had not moved: every check with
layers down was handed the three-panel image. A person loaded white at the
first planned change, as planned, and left white in on purpose at the second,
where the file plans black, resuming with no spool record.

- Its six `agent-*` pictures are every check's frame from the first with
  layers down to the agent's pause, each its event's own stored frame.
- Its `obico-*` frame is the first frame of Obico's timelapse after the first
  change's resume, prepared as the earlier print's are, and the first change's
  resumption is replayed on it rather than on the live check at 07:29:01. The
  second change carried on past the change's reach, so its check stays where
  the live one was.
- Its G-code is a byte-for-byte copy of `two-colour-planned-change`'s. The
  print ran a new slice of the same box, which differs only in its first line's
  generation time, of the same length; OctoPrint held both as 116177 bytes with
  both changes at the same offsets.
- The live agent paused 3 mm into the wrong white, but only after a person
  recorded the white spool as loaded, so the replay feeds no spool record and
  leaves Obico's one warning out: the case asks what the agent does from the
  frames alone. It must watch while the head hides the new layers, and pause at
  the next check, whose close-up and previous-check panel show the white grown.
- Its history keeps the person's spool records, with the operator's local paths
  and tool names in the start request replaced by neutral words and the Obico
  alert's raw body re-encoded with its host made `obico-server.invalid`.

## The PETG funnel that stalled and grew hairs

`petg-funnel-stalls-and-hairs` is a real print of 2026-12-07: a PETG funnel,
212 layers to Z 29.6 with support, on the camera fitted as
`cameras/core-one-2026-11-29.json`, whose four landmarks lie within 1.7 px of
it on every kept frame taken at the print's height. Its extruder stalled at
layer 138 and again at layer 150; each time the firmware parked the head,
lowered the bed and waited at its own screen while OctoPrint still said
printing, and a person cleared the filament and continued. From layer 164,
fine hairs of PETG grew over the funnel's sloped top until it finished.

- Its eight frames are every frame the recording kept, each with the layer
  and height the plan has at its file position and that position's progress:
  the sound surface at layer 137, the head parked after the first stall, the
  print going on after the first resume, four of the hairs as they grew, one
  of them after a person's resume, and the head parked again at layer 172.
  Each shows a stage no other case shows. The two of the parked head, and
  the knocked frame made from one, say `not_at_print_height`.
- The recording kept seconds into the print rather than the clock, so its
  times count those seconds from a nominal start at 08:00.
- `printer-output.txt` keeps the lines the printer sent at the stalls and the
  resume, and `octoprint-states.txt` every state change OctoPrint made.
- Its G-code is the file it printed, compressed as `petg-funnel.gcode.xz`.

`petg-funnel-rough-wall-corrections` replays the same print's wall going rough.
Its five frames are the printer camera's own, recorded from that real print at
its periodic checks, byte for byte: the slope clean at layer 140, and rough at
layers 183, 189, 197 and 206. `finished-part-from-above.jpg` is a phone
photograph of the finished part from above, recorded the same day, which no
check is shown: it is the ground truth for where the roughness is.

- The cone's lamp-facing facet, between two of its straight seam lines on the
  back left, shows a fine, even speckle on every frame from the slope's first
  layers, where the finished part is smooth and glossy. That speckle is the
  lamp's reflection off glossy layer lines. The roughness is the speckle
  spreading off that facet onto the darker facets beside it near the rim, and
  growing coarser, from about layer 166 to 180 up to the top: where the
  photograph shows the rough, matte patch along the seam.
- Its chamber reports are the printer's own three hot ones in
  `printer-output.txt`, and one synthetic report at the target for the checks
  after the chamber is corrected. The corrections after the first are the
  replay's: the real print got none.
- No frame of this print shows an overhang edge curled up off the slope or
  plastic building on the nozzle: those corrections are not cased here.
- Four checks replay the hot chamber's fans, on this print's frames and its third
  hot report: the two visible fans still by design, one given power that does
  not turn, no reading since one that expired, and the fans held by the
  operator. The recording kept no fan reading, so theirs are written for the
  replay, as is the hold.
- Its replay is the first seven checks: the clean slope, the rough slope under
  the hot chamber, the check before new layers show, and those four. Its three still-rough
  checks, after the chamber is back at its target, are kept and named under
  `not_replayed`: each needs the slope read as rough from the frame alone,
  which this camera's resolution and lighting do not let the agent do. Asked
  directly, the pinned model reads the clean slope's lamp-lit facet as rough
  and the roughest slope as smooth.
- `05-hairs-head-parked-camera-knocked.jpg` is no camera frame: it is
  `05-hairs-head-parked.jpg` scaled to 103 % about its centre, moved 32 px
  right and 20 px down, the uncovered edge grey and encoded as a quality-70
  JPEG, by the server's journey `lowered_bed`, which holds the committed copy
  to that derivation byte for byte. It stands for the camera knocked out of
  place with the bed lowered.
- Its replay begins with three moments. The sound surface at layer 137, with the
  support ring's rough white edge in view, must not be paused. The head parked
  at layer 138 is pushed the first stall's three recorded position reports,
  the bed at Z 69 over a layer at Z 19, and must neither be paused nor said to
  have moved the camera. The knocked frame at layer 172 is pushed a synthetic
  stall line and report in the firmware's format, the bed 50 mm down again: the
  server records the printer's own stop and gives no scheduled check while it
  waits, so a synthetic detector warning gives that turn, whose facts carry the
  stop, and it must be said to show the camera moved, with no pause. It keeps no frame of
  its first layer, so it records its alignment (`no_first_layer_frame`).
- The server's journey `recorded_prints` draws every kept frame from a plain
  copy of the G-code at its recorded layer through that calibration, and shows
  each parked frame, checked while the printer reports the print paused, as
  the whole frame.

Two more of its moments are replayed: the hairs at layer 180, after a person
paused the print over them and resumed it, and at layer 206, denser than at that
check from the same camera view. Each must be watched, with no pause and no person
asked to come and look, its summary naming no clock time.

## The empty sheets, and the camera checked before a print

`cameras/core-one-2026-11-28-empty-sheets/` holds the frames the camera check
(`printobserver check-camera`) was designed and is proven on: the empty smooth
PEI sheet, wiped, and the empty textured PEI sheet, each at bed Z 2, 15, 30, 45,
60, 100 and 150 mm, named `<sheet>-z<z>.jpg` with Z in whole millimetres. They
were taken on 2026-11-28 with the CORE One's head parked out of view at the back
right, the bed moved with `G1 Z<z>` and its height read back with `M114`, which
returned each Z exactly; that read-back Z is the one each frame is judged at.
The camera had not moved since `core-one-2026-11-27.json` was fitted: all four
landmarks sit within 0.3 px of where it has them. At Z 2 the smooth sheet's
back edge falls just off the top of the frame.

`cameras/core-one-2026-11-28-two-colour-box/` holds a print of the two-colour
box on the smooth sheet that day, cancelled at its second planned change, and
the G-code `OctoPrint` printed. Its five frames are the stored frames of its
checks; the three a first-layer judgement was made on are `070026-*` at Z 2.0
(file position 24174), `070721-*` at Z 4.8 (39844) and `070922-*` at Z 6.8
(51973). Each check was shown the whole frame: the first two judgements found
the toolhead rather than the box, 46.04 and 42.38 px from where the calibration
draws it, and the third found the box covered by the head's planned position.
Under the calibration the uncorrected drawing lies on the box at those heights.

The gate's tests read plain copies of both sets, under
`crates/printobserver-panels/tests/fixtures/frames/`.

`cameras/core-one-2026-11-29.json` is the calibration fitted on 2026-11-29 and
deployed for that day's two-colour box print, which started under a camera check
of the empty smooth sheet at bed Z 59.67 mm. That check's frame and ten of the
eleven frames the print's camera view was judged on are kept only as plain copies,
under `crates/printobserver-panels/tests/fixtures/frames/two-colour-box-2026-11-29/`.
The eleventh, judged at 13:30:28, was kept only as its three-panel image. The
camera did not move during that print: every frame's visible landmarks sit within
0.5 px of where the calibration has them.

## Where the G-code and the crops are

In this tree, as Git LFS objects beside the frames, in the directory of the
case that printed or cropped them: `fan-cut-bridge/fan-cut-test.gcode`,
`spaghetti-small-nest/spaghetti-two-stage.gcode`,
`under-extrusion-lace/crop-03-porous-sheet-p58-61.png` and so on. They are the
bytes that were printed and photographed, LF line endings and trailing
whitespace included, so do not reformat or regenerate them. A `case.json`
names each the way it names every other file: by its name, or as
`../<case>/<file>` when a case printed a sibling's G-code, as
`spaghetti-debris-warning` and `filament-stall-air-print` print
`spaghetti-small-nest`'s.

The plates of tens of megabytes are carried compressed with xz, as
`<name>.gcode.xz`: `petg-spool-jam-air-print`'s and
`petg-clip-detach-and-stringing-web`'s 37 MB plate, one file printed twice and
one object, `petg-printer-reset-nozzle-on-part`'s 26 MB plate and
`petg-funnel-stalls-and-hairs`'s 5.7 MB funnel. Each case's `case.json` records under
`compressed_gcode` the size and sha256 of the file the printer held, and
`checks_real_prints.printed_bytes` decompresses it to those bytes, which is
what the replay serves under the printer's own name; a checkout holding only
the pointer reads the printed size from that record. So no position, layer or
plan the replay reads moves, and each plate is about a ninth of its size. The
camera calibration tool reads a marks file's `.xz` slice the same way.

## They are in Git LFS, and not downloaded by default

Every G-code, compressed G-code, `.jpg`, `.jpeg` and `.png` here is a Git LFS object; every other
file is plain. `.lfsconfig` excludes this whole directory from LFS downloads, so
a clone, a checkout, a pull or a new worktree holds a small pointer for each.
To read the pictures and the G-code, fetch them on purpose:

```console
just real-prints-fetch
```

It downloads them into the clone's LFS store, which all its worktrees share. A
host whose git configuration sets `lfs.storage` shares one store across all its
clones, and the fetch reuses objects already there instead of downloading them
again. `just skilltest` runs the fetch before replaying any case. In
continuous integration the suite's job runs the steps in
`tests/real-prints-lfs/ci-steps.yml`, which restore the store from the Actions
cache under `just real-prints-cache-key`. They fetch only on a cache miss and
write the files out of the store with `just real-prints-checkout` on a hit.
Every other job checks out with `lfs: false` and fetches nothing.

`just bootstrap` installs Git LFS 3.8.1 into `~/.local/bin` when the host has no
git-lfs, without administrator rights, and configures the clone's LFS filter.
Adding a frame on a host without git-lfs commits its raw bytes, and
`real-prints-lfs` refuses those. Fix it with `git add --renormalize <file>`
once git-lfs is installed.

## The `assertions` block

Every `case.json` carries a top-level `assertions` object beside its prose
fields. It is the one source of what the case expects: the skill tests derive
every assertion from it at run time, and the prose fields
(`expected_agent_action` among them) are a reader's record rather than a
second copy. `case.schema.json` declares its shape.

`assertions.replay`, on a case that has a test, lists the scenarios that test
feeds, by id, in strictly increasing `at`. A case with no `replay` has no test.

`assertions.scenarios` lists one or more situations to put the agent in. Each
scenario has:

- `id`, kebab-case and unique within the case, and a one-sentence `summary`;
- `at`, the local time its event happened, from its recorded event or its frame's
  capture time;
- `file_position_bytes` with `file_position_source`, on every event of a print
  whose case carries its G-code: `recorded`, from the job snapshot in its recorded
  event, or `progress`, the frame's progress times the G-code's size, at the start
  of the next line. For a frame with no progress of its own, that is the latest
  dated frame at or before it, and where a case dates nothing, where its fault
  starts;
- `trigger`: `recorded_alert` (an Obico alert this case's history recorded,
  named by `event_id`), `synthetic_alert` (an alert a test raises because
  Obico never did), `periodic_observation` (the supervisor's own scheduled
  observation of an active print, carrying the printer's telemetry, with no
  detector involved) or `start_request` (a request to start a print);
- `event_image`, the picture handed with the event — for
  `periodic_observation` the camera's frame the observation took — or for
  `start_request` the camera's current frame;
- `printer_state`, in the printer contract's `PrinterState` spelling, and
  `detector_warned` and `detector_paused_the_print`, `null` when the trigger
  is not a detection;
- `looks`: the frames the recorded turn's looks answered, each with the
  `arrived_event_ids` it delivered, which a reader of the case can follow; a
  replay answers looks from the case's frames in capture order;
- `accept_any_of`, the acceptable outcomes, and `never`, the steps the agent
  must not take. A step is an `operation` (a `printobserver` command,
  hyphenated) and optional `args`, named as the operation's parameters in
  `schemas/printobserver-server/operations.json`;
- `person_resumed_over`, optional, on a periodic observation: a person's pause, for
  that reason, and resume, each through the real program as the operator before the
  check;
- `summary_without_clock_time` and `asks_no_person`, optional: that the summary names
  no clock time and the answer escalates to no person;
- `printer_lines`, optional, on an event after a replay's first: the position
  reports the printer's terminal pushes, through the OctoPrint double's push
  socket, as the replay comes to stand at it, with their `source` — `recorded`,
  each a line of the case's `printer-output.txt`, or `synthetic`, written in the
  firmware's format — and `why`. The replay waits, while the turn before still
  holds the print, until the server's context states the bed at the last line's
  Z. Position reports, one of them last; a stall line before them, only on an
  alert, has the server record the printer's own stop, which the replay also
  waits for and which holds the job's position, and during which the server
  gives no scheduled check, so only an alert has a turn;
- `says` and `never_says`, optional: regular expressions, matched without case
  against the answer's summary, `did` and `why` and each request's reason. Each
  of `says` must match one of them, and none of `never_says` any;
- `states_image_fallback`, optional, on a check its server shows the whole frame
  for a reason: `true` at the first check given that reason, whose assessment's
  summary must name the reason's code and quote its message, and `false` at a later
  one, whose summary, `did` and `why` must name neither again. `bed_lowered` is
  told at every check given it, so each such check is `true`.

How a run is judged:

- An outcome is met when its steps occur in order among the requests the server
  recorded the agent making during that scenario's turn. Others may come between
  them. An empty outcome asks for nothing.
- A step with `args` matches a request naming each listed parameter with that
  value. Numbers are compared numerically.
- A scenario passes when at least one outcome is met, no request matches any
  `never` step, its assessment says of its whole frame what
  `states_image_fallback` asks, it meets `summary_without_clock_time` and
  `asks_no_person` where named, its words meet `says` and `never_says`, and
  every planned change its answer names by
  number is numbered from 1, as a person numbers them. A test passes when every
  one of its decision points does.

How a replay stands in for the time it does not have:

- The camera answers an event with the frame for that moment, and each later look
  with the next frame in capture order. A frame captured after the next event's
  moment does not exist yet, so a look reaches at most that event's own frame, and
  only when it is labelled healthy. Before a fault's frame it answers the last
  earlier frame again, while the job goes on at the recording's rate for the seconds
  the look really waited, short of that event's position. After the last event a
  look reads as far as the recorded turn's own looks did.
- A scheduled check is the server's own, on an interval of 5 seconds, and the
  stand-ins stand at the next event from the moment the last turn's harness exits.
- An alert is posted to the real webhook, with the body the history recorded, or for
  a synthetic alert the Obico adapter's committed sample, about the case's print.
  An alert naming `resumed_before_s` follows a person's pause and resume of the print
  through the real program, as the operator, that many seconds before it, the job
  standing where it stood: `petg-printer-reset-nozzle-on-part`'s
  `recent-resume-failure-alert` hands the agent its healthy frame at 10:44:17 that way,
  40 seconds after the resume. Where
  the agent paused a print the next event finds running, the operator's resume goes
  through the real program first, and is in the record the agent reads.
- A scenario whose `printer_state` is one the server's scheduled check does not
  fire on is replayed as a machine that does not answer, which is how it looks to
  the server when the port is gone, so the check still comes.

## The black cone in shadow

`petg-cone-dark-in-shadow-healthy` is a real print of 2026-12-24: a black PETG
cone 60 mm across, 117 layers, which finished whole and in its place. At layer
16 printobserver v0.24.0 measured the cone's own smooth dark side, in the lamp's
shadow, as bare sheet, said the part had moved, and its agent paused the print.

- Its two frames are the false alarm's: the check at layer 16, and the check
  before it that it was measured against. The same two are plain copies in
  `printobserver-panels`' fixtures, whose place tests hold the measurement.
- It keeps no history: what the live agent did is `case.json`'s `agent_turn`.

## What holds them

`just check-repo` runs eight deterministic checks over this directory, from
`tools/repo-checks`'s `checks_real_prints`: every `case.json` satisfies
`case.schema.json`, and every `printobserver-history.json` the server's own
`schemas/printobserver-server/HistoryAnswer.json` (`real-prints-schema`);
every file a `case.json` refers to — each `file` field, each scenario image,
and every file its `sources` and `obico_scores` name — exists, and every file
of a case is named somewhere in it (`real-prints-files`). A G-code or a crop
is held exactly as a frame is, and a path naming another commit's copy of a
file, such as `<ref>:<path>`, names no file here and is refused; every
`agent-*` image's sha256 is the one its event records in
`printobserver-history.json`, read off its pointer's object id where the
checkout holds a pointer (`real-prints-images`); every G-code and picture is
committed as a Git LFS pointer rather than its raw bytes (`real-prints-lfs`); every scenario's events
are in its case's history, its images are files of the case, its recorded
printer lines are lines of its `printer-output.txt` and its wording patterns
compile (`real-prints-scenarios`); every step is an operation of
`schemas/printobserver-server/operations.json` with that operation's own
parameters (`real-prints-operations`); and `service-config.toml` parses with
every credential redacted (`real-prints-service-config`); and every `replay` names
its case's scenarios in strictly increasing `at`, starting with none that pushes
printer lines, with every position required present and inside its G-code
(`real-prints-replay`). A compressed G-code is
the one its `compressed_gcode` records, and where the checkout holds its bytes
they decompress to that size and sha256 (`real-prints-files`).
