# repo-e2e

The rules the end-to-end tier is held to when its journeys run beside each
other. The root `AGENTS.md` holds the repository-wide rules; this file holds the
ones only this tier carries. This project is the tier's harness — `journey`,
`journey_session`, the launchd stand-in — and the journeys over the harness
itself; every other journey is in a project beside it.

- **A journey goes in the project for what it exercises.** Each `repo-e2e-*`
  project's `implicitDependencies` are what its journeys drive or import, and
  are what selects it at the affected tier: `-gate` (bootstrap, clones, hooks,
  the cargo contract, the Windows-target lint), `-tier` (the tier's selection,
  edged to every end-to-end project because it asserts their edges), `-sdk`,
  `-printer`, `-install` (the install scripts and the release probe, carrying
  the program as an artifact), `-service` (installs, upgrades and migrations
  that then run the real supervisor), `-release` (shipped artifacts and the
  registry proof), `-server`. A journey that runs the real program edges on
  `printobserver` and waits on its build; one that only carries it does not.
  `repo-e2e-tier`'s `test_gate_tier_journey.py` holds the selection, and
  `repo-e2e-independent`'s `test_end_to_end_projects.py` names every file's
  project and refuses one no project collects — add a new file there.
- **The selected journey projects are one session.** Nx runs the `test-e2e`
  tasks one after another (`nx.json`); the first selected one leads a single
  pytest session over every selected project's journeys and each task answers
  for its own (`repo_checks.e2e_session`), so the long xdist groups still pack
  beside the rest. Each project's command is one of `e2e_session`'s two forms;
  a project carrying an `alone` journey uses the two-pass one. A conftest takes
  every hook `journey_session` hands on, including the session's.
- **A journey that shares something declares it.** Journeys run beside each
  other under pytest-xdist. What a journey touches beyond its own copy, its own
  temporary directory and a stand-in bound to port 0 — a fixed path under the
  repository root, a build into that root's `target`, a host service, a program
  its own deadline bounds that another journey would slow — is one of
  `tests/journey.py`'s xdist groups, set as the module's `pytestmark`. A group keeps its journeys on one worker, one after
  another, across every project the session runs. A journey that cannot share the host with any other is marked
  `alone` instead, saying why, and runs after the parallel pass. A journey is
  never made to pass beside another by loosening what it asserts or how long it
  waits. Something it only reads is no group's, and `journey.py` says what that
  covers.
- **A journey that behaves the same on every platform goes to
  `tests/repo-e2e-independent`**, tagged `platform:independent`, for journeys
  that drive only this repository's own tooling, workflows and records. It is
  no session member: CI runs it once, in `lint`.
- **Each session ends by naming where its time went:** the slowest test files,
  each summed over its tests, under the `--durations` list. Choose a cut from
  that, not from a single test's figure.
