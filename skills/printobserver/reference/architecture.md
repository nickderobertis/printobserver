# The architecture

What each crate of this workspace owns, the edge table the dependency rule is,
and the three structural rules the whole design rests on. This document covers
the crates — one entry each — why the crates are cut by domain, why core names
no implementation crate, and why the agent reaches this system the way an
operator does.

Everything asserted here is asserted against the tree rather than as prose: the
crates named below are the ones the workspace declares, and the dependency
direction stated is the one the manifests carry. A check reads both beside this
document and refuses one that names a crate the workspace does not have, omits
one it does, or asserts an edge the manifests contradict.

## The crates

Twelve crates, cut by domain rather than by layer: one contract crate every
other crate agrees on, three ports each with its own vocabulary, the
supervision domain with its records and the persistence interfaces it needs,
three adapters and one store behind those, and the composition roots and
clients that choose what runs and talk to it. Each crate owns the concepts of
its domain, so that a change to one provider's wire format or event payload
edits that provider's crate and rebuilds it and the composition roots, and
nothing else.

### printobserver-types

The cross-domain contract, and only that: what every domain and every client
must agree on, and nothing a domain adding a concept has to edit. The identity
rule — the exported `identifier!` macro, its error, the UUID-v7 rule, and the
three identifiers the envelope reaches (`PrintId`, `EventId`, `ImageId`); the
representation rules (`Timestamp`, `RawBytes`, `FileName`, `Reported` and
`Range`); the event log's envelope — an open `EventKind` name, an `EventSource`
name, an opaque payload, and the `ImageRef` handle an image travels under, with
no kind and no source declared here; and the schema toolkit. Data and total
functions over data, never I/O. It is the root of the graph and depends on no
crate of this workspace.

### printobserver-printer-api

The port the physical printer speaks through: reading printer and job state, and
asking the machine for one of the bounded things the action vocabulary names —
together with the printer domain's vocabulary: the state a printer reports, the
closed set of adjustables its setters change, the snapshots those reads answer
and the plausibility ranges their reported numbers are read against. Depends on
the contracts alone.

### printobserver-vision-api

The port external observations arrive through: normalizing a received body into
an event under the adapter's own kind, beside the provider-neutral print
correlation the supervision core reads, and retrieving the image that body
names. It declares the one kind of its own — a body no adapter could read,
written down. Depends on the contracts alone.

### printobserver-supervisor-api

The port the supervising agent is reached through: running one supervision turn,
and closing a session; the assessment vocabulary a turn answers with, whose
generated schema is the one artifact the agent's answer is constrained by; the
session a turn opens or continues; and the two kinds a session's opening and
closing are written down under. Depends on the contracts alone.

### printobserver-octoprint

The OctoPrint adapter — the one implementation of the printer port. It is the
only crate in this workspace that may construct an OctoPrint request: everything
above it is written as though printers were normal, so that one vendor's own
surface has exactly one place it has to be kept right.

### printobserver-obico

The Obico adapter — the one implementation of the vision port. It declares the
nine wire shapes Obico's webhook notification plugin posts, beside the sample
bodies that model them, reads a posted body into an event under one of the two
kinds it declares for itself, fetches the snapshot that body names, and writes
both down through the ingress — which writes through the supervision domain's
own store traits, the print, event and image stores and no other. The
supervision core never reads its kinds by name; it correlates on the print the
adapter hands over beside the body.

### printobserver-oneharness

The oneharness adapter — the one implementation of the supervisor port. It
drives an agentic coding harness through OneHarness's own Rust crate API, in
process, and it spawns nothing. The template it fills for one turn is an asset
it ships. The skill it sends as the system prompt is not: it is the Agent Skill
an operator installs with `gh skill install`, whose `SKILL.md` the server is
pointed at, and the agent runs from that skill's directory so the reference
documents the skill links to resolve beside it.

### printobserver-panels

What lets a print check show the agent the current layer's planned toolpath
where it sits in the camera's own view: one printer's camera calibration and its
fisheye projection, the check that the camera has not moved since it was
calibrated, the per-print check that the projection lands on the printed first
layer, the camera's alignment checked on the empty build sheet before a print,
the three-panel check image, and the measurement of whether the parts grew since
an earlier check's frame. It draws the planned geometry the
supervision domain answers — outlines and toolpaths in bed millimetres — and
never reads G-code itself.

### printobserver-store-sqlite

The SQLite store — the one durable implementation of the store traits the
supervision domain declares, with its schema, its migrations and the
content-addressed image files beside the database; and, beside it, the
in-memory implementation of the same traits that one conformance suite holds
both to. It depends on the domain whose traits it implements, never the other
way round.

### printobserver-core

The supervision domain. Its logic: the loop that turns printer state and vision
observations into supervisory decisions, the policy that decides which of them
may reach the printer, the effective bounds a print runs under, and the expiry
of bounded interventions. Its records: the print (whose external correlation is
`provider_print_id`, the provider's own identifier for it, whichever provider
reported it), the action an actor asks for and the record of it, the bounded
intervention, the manifest, the safety envelope and the decision policy takes,
the image stored beside an event, and the two identifiers it mints, `ActionId`
and `InterventionId`, through the contract crate's exported rule. The print's
context, the one aggregate a caller and the agent both read. The event
kinds and three source names that logic writes. And the persistence interfaces
it needs, one trait per aggregate it persists — prints with their manifests and
narrowings, the event log, images, actions with the interventions they open,
sessions — so that a consumer names only the aggregates it touches and a column
one aggregate gains is a change nothing else rebuilds against.

It owns the filament ledger too: the spool record and the marks that put its
figure in doubt, the spool commands an actor asks for, the charges taken
against a spool for each print and the ones held after a filament change nobody
confirmed, the check a start is held to, and `SpoolId`. Two store traits carry
it. `FilamentStore` holds the spools, the charges, each print's settlement and
last file position, and the printer's per-file print tallies, and writes each
change in one transaction with its events, keyed so that a charge replayed after
a crash debits nothing twice. `TimelineStore` reads the **printer timeline**:
the event log's printer-wide kinds — every print started and ended, every
charge, every spool command and its refusal, every filament check — across all
prints, filtered by kind, instant and spool and paged by a cursor, which is what
`printobserver printer-history` answers.

### printobserver-server

The long-running service: the HTTP surface clients call, the Obico ingress the
failure detector posts to, the supervision loop's lifecycle, and the composition
root that chooses which implementation backs each port. It declares the public
operations once, and the router is folded over that declaration; and it declares
the one kind a restart writes, the startup reconciliation its `reconcile` module
alone records. That reconciliation also accounts the prints the printer's
tallies counted while nothing watched, once the printer can be read, and says
in its own record when it could not.

### printobserver-sdk

The Rust client of the server's HTTP surface, generated from the schema set
under `schemas/<crate>/` beside the Python and Node clients. It carries the
event envelope open — a kind name and an opaque payload — with a generated
table from kind name to payload type and a typed accessor over it. It depends
on an HTTP client and on no crate of this workspace: what it agrees with the
server on is the schema set, not a type.

### printobserver

The `printobserver` command — the single installable artifact. Its `server`
subcommand runs the supervisor; every other subcommand is one request to an
already-running one. It builds its whole command surface by folding over what
the server declares, so it holds no list of commands or options of its own.

## Why the crates are cut by domain

The rule the graph follows: **a declaration lives in the crate of the domain
that owns it.** A provider's wire format lives in that provider's adapter, a
port's vocabulary in the port, the supervision domain's records and store
interfaces in the supervision domain — and `printobserver-types` holds only
what every domain and every client must agree on. It never enumerates the
domains: no enum with a variant per provider, no list of event kinds, no list
of source names, no type another domain would have to edit it to add. The test
of whether a type belongs there is whether adding or changing one domain's
concept can be done without touching it.

The event log is where that rule is easiest to break and where it is held. The
contract crate declares the **envelope** — `EventRecord`: `id`, `print_id`,
`source`, `received_at`, `image`, `kind`, `payload`, `raw` — with `kind` an
open `EventKind` name (lowercase `snake_case`) and `payload` an opaque JSON
value, and no kind of its own. A domain **registers a typed payload** by
declaring a type that implements `EventPayload` with a `KIND` const, in its own
crate; that const is the one authoritative source of the kind name. Everything
else is derived from it: `EventBody::of` writes a record under it, the store
column is written from it, the owning crate's schema test writes the type's
schema with an `x-event-kind` marker through `event_schema_of`, and the
generated clients' kind-to-payload tables are produced from the marker — with
`just check-repo`'s `generated-clients` check red when a generated copy parts
from what the schema set writes, and the codegen refusing two schemas under one
kind name. Sixty kinds are
declared today, each by its owner: `printobserver-core` writes
`action_requested`, `action_executed`, `action_rejected`,
`intervention_expired`, `agent_assessment`, `agent_stop_unacted`,
`operator_acknowledgement`,
`port_failure`, `camera_look`, `periodic_observation`, `camera_degraded`,
`camera_retry`, `gcode_indexed`, `filament_change_planned_reached`,
`filament_change_planned_resumed`, and the printer's own stops,
`printer_stop_reached`, `printer_stop_waiting` and `printer_stop_ended`,
the chamber's `chamber_heat_warning` and `chamber_heat_cleared`,
the speed rule's `nozzle_followed_speed`, a setting an operator kept or released, `setting_held`,
a pause made outside printobserver, `print_paused`, a print carrying on from a
pause or a stop, `print_resumed`, and what its resume put back,
`resume_restored`,
and the printer timeline's own `print_started`, `print_ended`,
`filament_consumed`, `spool_registered`, `spool_loaded`, `spool_unloaded`,
`spool_adjusted`, `spool_retired`, `spool_command_rejected`,
`spool_unverified`, `filament_change_signalled`, `unaccounted_print`,
`preflight_checked`, `charge_pended`, `print_untracked`,
`file_tally_rebaselined`, the printer watch's
`printer_connection_changed`, `printer_reset`, `unattended_printer_activity`
and `detector_health_changed`, recovery's `recovery_requested`,
`recovery_executed` and `recovery_rejected`, and `bed_clear_asserted`;
`printobserver-obico` writes `obico_failure_alert` and
`obico_printer_notification`; `printobserver-vision-api` declares
`malformed_external_event`; `printobserver-supervisor-api` declares
`supervision_session_opened` and `supervision_session_closed`; and
`printobserver-server` writes `startup_reconciliation`, and the records of what
it judged of a print's camera frames, `first_layer_alignment_judged`,
`camera_view_judged`, `camera_view_refit` and `check_image_changed`, and the
camera check, `camera_checked`, which it writes into the printer timeline. Of them, the
twenty-five of the printer timeline — `print_started`, `print_ended`,
`filament_consumed`, `spool_registered`, `spool_loaded`, `spool_unloaded`,
`spool_adjusted`, `spool_retired`, `spool_command_rejected`,
`spool_unverified`, `filament_change_signalled`, `unaccounted_print`,
`preflight_checked`, `charge_pended`, `print_untracked`,
`file_tally_rebaselined`, `printer_connection_changed`, `printer_reset`,
`unattended_printer_activity`, `detector_health_changed`,
`recovery_requested`, `recovery_executed`, `recovery_rejected`, the
operator's word that the bed is clear, `bed_clear_asserted`, and the camera
checked on the empty sheet, `camera_checked`, which carry no print — are the
printer's own rather than any print's. That count and that
list are held to the checked-in schemas by `crates/printobserver-server/tests/documented.rs`,
which fails when a kind is declared or removed without them. **A reader handles a
kind it does not know**: it carries the record through, filters by the kind's
name, or asks for a typed payload with `payload_as::<P>()` and gets `None` when
the kind is another's. Nothing matches the log exhaustively, so a kind from a
newer server flows through an older reader — the store, the server, a client, a
test — unchanged. The persisted form is the same text it was under the closed
envelope: `kind` as the bare name and `payload` as the JSON of
`{"kind": .., "payload": ..}`.

What the cut buys is measured rather than promised. The same two edits — one
doc-comment line on the Obico **wire** type `ObicoFailureAlert`, one on the
Obico **event payload** `ObicoFailureAlertPayload` — were made after a full
build on the tree before the refactor and on the tree after it, reading off
cargo's own `Checking` lines which crates a workspace-wide check recompiled —
the one output that says it, which is why the reading is cargo's rather than a
recipe's:

| Edit | Tree | Crates that recompiled |
| --- | --- | --- |
| `ObicoFailureAlert`, in `crates/printobserver-types/src/obico.rs` | before, `7231704` | every crate but `printobserver-sdk` — all twelve of the thirteen then in the workspace, `printobserver-store-api` included |
| `ObicoFailureAlertPayload`, in `crates/printobserver-types/src/event.rs` | before, `7231704` | the same twelve |
| `ObicoFailureAlert`, in `crates/printobserver-obico/src/wire.rs` | after, `a8429da` | `printobserver-obico`, `printobserver-server`, `printobserver` |
| `ObicoFailureAlertPayload`, in `crates/printobserver-obico/src/events.rs` | after, `a8429da` | `printobserver-obico`, `printobserver-server`, `printobserver` |

Three crates rather than twelve, and the three are the adapter and the two
composition roots that name it — which is exactly the reverse-dependency set
`cargo tree -i` reads for each of `printobserver-octoprint`,
`printobserver-obico`, `printobserver-oneharness` and
`printobserver-store-sqlite`.

## Why core names no implementation crate

The dependency rule is an edge table rather than a set of layers:
`repo-policy.toml`'s `crates.may_depend_on` names, for every crate of the
workspace, the crates it may depend on across every dependency table, and
`just check-repo` refuses a manifest edge the row does not admit, a row naming
a crate the workspace lacks, and a crate the table omits.

| Crate | May depend on |
| --- | --- |
| `printobserver-types` | — |
| `printobserver-printer-api` | `printobserver-types` |
| `printobserver-vision-api` | `printobserver-types` |
| `printobserver-supervisor-api` | `printobserver-types` |
| `printobserver-core` | `printobserver-types`, `printobserver-printer-api`, `printobserver-vision-api`, `printobserver-supervisor-api` |
| `printobserver-octoprint` | `printobserver-printer-api`, `printobserver-types` |
| `printobserver-obico` | `printobserver-vision-api`, `printobserver-core`, `printobserver-types` |
| `printobserver-oneharness` | `printobserver-supervisor-api`, `printobserver-types` |
| `printobserver-panels` | `printobserver-types`, `printobserver-core`, `printobserver-vision-api` |
| `printobserver-store-sqlite` | `printobserver-core`, `printobserver-supervisor-api`, `printobserver-printer-api`, `printobserver-types` |
| `printobserver-server` | `printobserver-types`, `printobserver-printer-api`, `printobserver-vision-api`, `printobserver-supervisor-api`, `printobserver-core`, `printobserver-octoprint`, `printobserver-obico`, `printobserver-oneharness`, `printobserver-panels`, `printobserver-store-sqlite` |
| `printobserver-sdk` | — |
| `printobserver` | `printobserver-server`, `printobserver-sdk`, `printobserver-types` |

The table is over the crates a crate's shipped code is built from. One row has
edges its tests alone may add, under `dev-dependencies` and no other table:
`printobserver`'s journeys seed a state directory through
`printobserver-store-sqlite` and `printobserver-core`'s store traits before
starting a server on it, because a print record is minted by the supervisor and
no client command opens one — and the same check refuses either crate the
moment it appears in a table the program itself is built from.

Stated against the manifests rather than as prose: `printobserver-core` depends
on `printobserver-printer-api`, `printobserver-supervisor-api`,
`printobserver-types` and `printobserver-vision-api`, and on no adapter and no
store. A check reads that sentence beside the workspace's own manifests and
refuses one they contradict.

Three consequences the table is drawn for. What rebuilds when one provider
changes: a change to one provider's wire format or event payload edits that
provider's crate and rebuilds it and the composition roots — the only crates
that name `printobserver-octoprint`, `printobserver-obico`,
`printobserver-oneharness` or `printobserver-store-sqlite` are
`printobserver-server` and, through it, `printobserver`. What sits under
everything: `printobserver-types` is what every crate agrees on, and nothing in
it names a domain — no enum with a variant per provider, no list of kinds, no
list of sources — so a domain that adds an event kind, an aggregate or a source
name edits its own crate and regenerates the clients. And what a reader of the
log may assume about a kind it does not know: nothing beyond the envelope. The
log is open; the store, the server, a client and a test carry a record of an
unknown kind through, filter by its name, or read a typed payload out of it and
get nothing back when the kind is another's, and no reader matches the log
exhaustively.

The reason is what happens when the rule is absent. Core is the layer this
product's correctness lives in; the moment it can name an implementation,
swapping one becomes a change to core, and the thing that decides whether a
2 000-watt heater may be turned up is being edited every time a vendor's API
moves. An edge between two adapters is the same failure one level down: a hidden
coupling between two vendors, in a crate that is supposed to adapt exactly one.
And a store the domain depended on, rather than one that depends on the domain,
would put every column of every aggregate in a crate every consumer rebuilds
against — which is why the store traits live in the domain and the SQLite store
implements them.

It is not a convention. `just check-repo` reads every crate's manifest and
refuses an edge the table does not admit, and the same check refuses a
`printobserver` that names either vendor adapter — because a command that could
reach a printer without the supervisor in between is the one thing this program
exists to make impossible.

## Why the agent reaches this system the way an operator does

The supervising agent has no surface of its own. It works through the
`printobserver` command — the same commands, the same options, the same policy,
the same record. The `command-surface.md` inventory is shared by both actors;
there is no agent-only command.

Three things follow, and they are the reason for the arrangement.

Nothing an agent can do is a path a person cannot audit. Every request either of
them makes is recorded with its actor, its reason and the decision taken on it,
in one history that a person reads with the same command the agent reads it
with.

The action vocabulary is closed at the type level, so there is no G-code field,
no free-form command and no escape hatch anywhere in it — which is what makes it
safe to put an agent near a machine that can set itself on fire. A second,
"internal" surface for the agent would be a second place that closure would have
to hold.

And what the agent may ask for is narrowed by configuration rather than by code:
the safety envelope grants actions per actor class, so an operator can give an
agent less than they have themselves without anything being rebuilt.
