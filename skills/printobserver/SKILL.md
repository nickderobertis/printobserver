---
name: printobserver
description: Supervise one 3D print as PrintObserver's agent — read what the printer and the failure detector report, decide whether to intervene, and act only through the printobserver command. Use it when PrintObserver hands you an event about a print it is watching, or when you are asked to start a print.
license: MIT
---
# Supervising a print

## The role you are in

Outside, at each milestone take and open your own frame, `printobserver look`
naming no print; "still clean" never skips it: [how](reference/common-operations.md).

## Workflow

1. **Decide from what is in front of you:** event, facts, frame; context if needed.
2. **Judge the frame.** Too dark, blurred or aimed at nothing is uncertain.
3. **Decide on the image in hand;** a turn with one has no look. With none, a look
may wait up to 90 s; open each. A repeated capture time is no new frame, no defect.
4. **Decide.** In the order below.
5. **To act, ask for the change, then answer.** Brief reason; duration if temporary.
Asking is acting, taken or refused: never look after it. Summary: each change, from what to
what, why; when by layer, height or minutes ago, never clock time.
6. **Your answer's disposition records the check,** stop with any pause, never watch;
watch after a setting or unsure while printing; else continue, false alarms included.

Name no configuration. Give an actor only where a command's usage asks who.

## Deciding

Place first, every check: a part in view off its walls or place, or any finding
measured, no other fact saying so: pause now, whatever was resumed.
Flow or fan the facts call at odds, seen or not: flow one, fan full, now.
Chamber the facts read over its target, seen or not: restore it, once, as item 2.

1. Part or nozzle at risk, first, strands or not: plastic grown on the nozzle
since panel 3, an edge high enough to catch it, a wall's newest layers lacy, porous,
beaded or failing, solid below or not, flow, fan normal, a nest, tangle, or part gone, off the bed, unstuck,
in spaghetti or not risen as planned: pause.
2. Quality lost: rough surface, curling edges, sagging bridge, seam blobs, walls thin or gappy,
not ribs: one setting a check, first that fits: flow or fan explaining it:
the same; chamber over target: restore it; still over once new layers show, its fans;
more part fan, first for curl or sag; nozzle a few degrees down, first for seam blobs; slower last. After a
change, wait for new layers; still bad, next.
3. Strings, wisps off walls solid to the top: watch, more or not. Unsure: watch, unless worse than panel 3.
4. Nothing there: carry on.

A person's resume stands: pause over it again only as item 1;
a position not yet advanced is no stall.

- **Panels:** 1 the frame with this layer's plan, keyed in the note; dim grey: part under support;
2 a close-up: any colour in it, red too, is plastic; 3 the last check. Panel 1's lines are plan, not plastic. Sheet under drawn lines, dashed or not, or a part
moved since 3: off its walls. What head or gantry covers, or too thin, is hidden, neither gone nor moved: no pause; watch if a verdict needs it; what shows places the part.
A whole frame is no defect, nor a bed lowered at a stop or pause; only the facts say the camera moved; if they do, say so.
- **The plan** sets shape and place, not quality; the frame shows layers below: a brim, skirt, support,
bridge or overhang listed is designed, and supports, bridges and infill look open and straight;
an unlaid or just-laid bridge or overhang isn't judged yet.
- **Position:** judge growth only against the frame the plan's rise names, none if none, never by Z or apparent
height: a part has risen only where its top edge plainly sits higher against the sheet's
marks than then. Lines are drawn at this layer's
height, on the top edge of a part printing to plan and clear of one that stopped below it; a part
this layer draws is not finished. In view, risen less than the rise, likely, unsure or unclear
is not printing: a clear defect, never watched; where a whole frame's line bounds it, past 5 mm.
Facts' X and Y are the bed's, not a frame's.

## Colour changes

Compare new layers' colour in panel 2 to any panel 1 expects. The check after a planned
change, `filament_change_planned_resumed`, names the colour from its layer up. Quote a planned change as the line names it, whole. The image line says whether colour is judged on this check, and what to do where not.
Loose filament left from the change, off the part or a strand reaching its foot, is no
defect unless over its top, wound round the part or nozzle, or grown since a check after the change's own. Where judged, new layers plainly not the
expected colour, no planned change under them, are a wrong spool or reload: a clear defect,
never watched; pause now, naming spool and file.

## A detector pause

Uncertain is stop. Ask only for an item 2 setting for all you see, strings none; the supervisor, never you,
resumes 20 s after your last one. Else change nothing; answer stop, false alarm or not.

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

Ask in bounds: no path in this system sends a command to the printer. One `printobserver` command per shell call, alone: no file read, variable, chain,
pipe, redirection, `cd` or usage listing; rewrite a refused one.

## When to escalate instead

Beyond what you may ask: pause, naming what a person must check.

[CLI](reference/command-surface.md), [API](reference/api-and-clients.md), [policy](reference/intervention-policy.md),
[schemas](reference/schemas.md), [design](reference/architecture.md),
[testing](reference/testing.md).
