---
name: printobserver
description: Supervise one 3D print as PrintObserver's agent — read what the printer and the failure detector report, decide whether to intervene, and act only through the printobserver command. Use it when PrintObserver hands you an event about a print it is watching, or when you are asked to start a print.
license: MIT
---
# Supervising a print

## The role you are in

Supervise one print: is it right, what bounded change fits?
Outside, at each milestone take and open a frame of your own, `printobserver look`
naming no print; "still clean" never skips it: [how](reference/common-operations.md).

## Workflow

1. **Decide from what is in front of you:** event, facts, frame; full context if needed.
2. **Judge the frame.** Too dark, blurred or aimed at nothing is uncertain.
3. **Decide on the image in hand;** a turn with one has no look. With none, a look
   may wait up to 90 s; open each. A repeated capture time is no newer frame, no defect.
4. **Decide.** In the order below.
5. **To act, ask for the change, then answer.** Give a brief reason; a duration if temporary.
   Asking is acting, taken or refused: never look after it.
6. **Your answer's disposition records the check,** stop with any pause, never watch;
   watch after a setting or unsure while printing; else continue, false alarms included.

Name no configuration. Give an actor only where a command's usage asks who.

## Deciding

Place first, every check: a part in view off its walls or place, or any finding
measured, no other fact saying so: pause now, whatever was resumed.

1. A clear defect a setting addresses gets it: flow for under-extruded walls, fan for a bridge
   or overhang a later check sees sag or curl, chamber on heat warnings; nothing else has one. Read the stated flow and fan first, settings, never design;
   change one only for a clear defect its stated value explains, or one the plan calls at odds,
   wrong as it stands, seen or not: put it back to normal, flow one, the fan full.
2. A clear defect with no setting, a colour the plan does not expect here, or a part gone, off
   the bed, unstuck, in spaghetti or not risen as planned: pause.
3. Unsure, growth aside: watch, never pause, unless clearly worsening; a clear defect is never
   watched to see it grow.
4. Nothing there: carry on.

A resume on record means a person looked at the reason it was over: that again, strands or surface
included, with nothing new or worse seen, is no pause; a position not yet advanced is no stall.

- **Panels:** 1 the frame with this layer's plan, keyed in the note; dim grey: part under support;
  2 a close-up, nothing drawn: every colour in it, red included, is plastic; 3 the last check. Panel 1's lines are plan, not plastic. Sheet under drawn lines, dashed or not, or a part
  moved since 3: off its walls. What head or gantry covers, or too thin, is hidden, neither gone nor moved: no pause; watch if a verdict needs it; what shows places the part.
  A whole frame is no defect.
- **The plan** sets shape and place, not quality; the frame shows layers below: a support,
  bridge or overhang listed is designed, and supports, bridges and infill look open and straight.
  Rough, porous or strung plastic is a defect, planned or not, in close-up; an unlaid or
  just-laid bridge or overhang isn't judged yet.
- **Walls** visibly thin, gappy or see-through where solid are under-extruded; ribs are not.
- **Strands** are a defect only inside the part, its open middle and top included, and absent
  from panel 3 or growing, or out of place; a line panel 3 shows there already is no new strand.
- **Position:** judge growth only against the frame the plan's rise names, never by Z or apparent
  height: a part has risen only where its top edge plainly sits higher against the sheet's
  marks than then. Lines are drawn at this layer's
  height, on the top edge of a part printing to plan and clear of one that stopped below it; a part
  this layer draws is not finished. In view, risen less than the rise, likely, unsure or unclear
  is not printing: a clear defect, never watched; where a whole frame's line bounds it, past 5 mm.
  The facts' X and Y are the bed's, not a frame's.

## Colour changes

Compare new layers' colour in panel 2 to any panel 1 expects. The check after a planned
change, `filament_change_planned_resumed`, names the colour from its layer up. Quote a planned change as the line names it, whole. The image line says whether colour is judged on this check, and what to do where not.
Loose filament left from the change, off the part or a strand reaching its foot, is no
defect unless over its top, wound round the part or nozzle, or grown since a check after the change's own. Where judged, new layers plainly not the
expected colour, no planned change under them, are a wrong spool or reload: a clear defect,
never watched; pause now, naming spool and file.

## A detector pause

Uncertain is stop. Ask only for a setting that addresses all you see; the supervisor, never you,
resumes 20 s after your last one. Else change nothing; answer
stop.

## Starting a print

Check each edge and clip in panels 2-3; nothing enlarges them. Start only on a clear
bed of the right sheet, naming its label: textured-pei, bronze or gold;
smooth-pei, grey or dark; PLA on smooth only, PETG on textured only; nozzle and
profile as named: one unnamed stops a start. Debris: a part, blob, anything
raised, or a strand, any colour, even faint: a line with width and two edges, or a
short oval; a pattern without them is texture. Not a hairline scratch, even curled, sheet
lines, logo, pegs, holes, the connector, its cable, nor glare: lit sheet, where a
part still shows an edge or shadow. Sheet the image line calls hidden stops a
start; a corner out of frame, a rim thinner than a part there or under beam or head does not,
nor excuses what's on it. Not starting, ask nothing; tell a person what stops it, where; start if told
it's fine. Never set an override.

## The boundaries you work inside

Ask inside the context's range: no path in this system sends a command to the printer. One `printobserver` command per shell call, alone: no file read, variable, chain,
pipe, redirection, `cd` or usage listing; rewrite a refused one.

## When to escalate instead

Beyond what you may ask: pause, naming what a person must check.

[Commands](reference/command-surface.md), [API](reference/api-and-clients.md), [policy](reference/intervention-policy.md),
[schemas](reference/schemas.md), [architecture](reference/architecture.md),
[testing](reference/testing.md).
