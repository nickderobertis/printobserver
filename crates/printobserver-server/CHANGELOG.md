# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
## [0.25.0](https://github.com/nickderobertis/printobserver/compare/v0.24.0...v0.25.0) - 2026-12-26

### Added

- *(supervisor)* [**breaking**] let an operator keep a setting for one print, and judge the chamber by its real fans ([#524](https://github.com/nickderobertis/printobserver/pull/524))
- *(supervisor)* [**breaking**] report a resume only once the printer has carried on, and record pauses made elsewhere ([#522](https://github.com/nickderobertis/printobserver/pull/522))

### Fixed

- *(ci)* build pull request tests as the release budgets do, and stop an unused test helper failing releases ([#527](https://github.com/nickderobertis/printobserver/pull/527))
- *(supervisor)* stop reading a dark part in shadow as moved, and measure twice before saying so ([#523](https://github.com/nickderobertis/printobserver/pull/523))
## [0.24.0](https://github.com/nickderobertis/printobserver/compare/v0.23.1...v0.24.0) - 2026-12-24

### Added

- *(supervisor)* [**breaking**] check a print before it resumes, and put back what a pause may have reset ([#492](https://github.com/nickderobertis/printobserver/pull/492))
- *(supervisor)* [**breaking**] correct a quality loss instead of pausing for it, and let a person's decision stand ([#490](https://github.com/nickderobertis/printobserver/pull/490))

### Fixed

- *(test)* stop the release budget build failing on an unused printer-stop fixture ([#496](https://github.com/nickderobertis/printobserver/pull/496))
- *(supervisor)* stop two resume and slow-down journeys failing on the release ([#495](https://github.com/nickderobertis/printobserver/pull/495))
- *(supervisor)* tell the agent the bed is lowered, so a parked printer is not taken for a moved camera ([#489](https://github.com/nickderobertis/printobserver/pull/489))
## [0.23.1](https://github.com/nickderobertis/printobserver/compare/v0.23.0...v0.23.1) - 2026-12-22

### Fixed

- *(supervisor)* act on what the server measured, and enlarge the bed's clip corners before a start ([#486](https://github.com/nickderobertis/printobserver/pull/486))
## [0.23.0](https://github.com/nickderobertis/printobserver/compare/v0.22.0...v0.23.0) - 2026-12-22

### Fixed

- *(supervisor)* act on what the server measured, and enlarge the bed's clip corners before a start ([#486](https://github.com/nickderobertis/printobserver/pull/486))
## [0.22.0](https://github.com/nickderobertis/printobserver/compare/v0.21.1...v0.22.0) - 2026-12-22

### Added

- *(actions)* [**breaking**] read the chamber and heatbreak, warn when they run hot, and let the agent put cooling back ([#483](https://github.com/nickderobertis/printobserver/pull/483))
- *(supervisor)* [**breaking**] recognise a resume made outside printobserver, and let the print move before judging it ([#481](https://github.com/nickderobertis/printobserver/pull/481))
- *(obico)* find the detector's printer without being told, and check before a print that it is being read ([#479](https://github.com/nickderobertis/printobserver/pull/479))
## [0.21.1](https://github.com/nickderobertis/printobserver/compare/v0.21.0...v0.21.1) - 2026-12-21

### Added

- *(supervisor)* [**breaking**] recognise a stop the printer made itself, tell the person at once and remind them ([#478](https://github.com/nickderobertis/printobserver/pull/478))
## [0.21.0](https://github.com/nickderobertis/printobserver/compare/v0.20.2...v0.21.0) - 2026-12-21

### Added

- *(supervisor)* [**breaking**] recognise a stop the printer made itself, tell the person at once and remind them ([#478](https://github.com/nickderobertis/printobserver/pull/478))
## [0.20.2](https://github.com/nickderobertis/printobserver/compare/v0.20.1...v0.20.2) - 2026-12-06

### Added

- *(frames)* accept lossless PNG camera frames and prove panel 1 on the real banded sign ([#464](https://github.com/nickderobertis/printobserver/pull/464))
## [0.20.1](https://github.com/nickderobertis/printobserver/compare/v0.20.0...v0.20.1) - 2026-12-06

### Added

- *(frames)* accept lossless PNG camera frames and prove panel 1 on the real banded sign ([#464](https://github.com/nickderobertis/printobserver/pull/464))
## [0.20.0](https://github.com/nickderobertis/printobserver/compare/v0.19.0...v0.20.0) - 2026-12-04

### Added

- *(check-image)* draw the current layer's whole plan and progress on panel 1, and tell the agent the same ([#442](https://github.com/nickderobertis/printobserver/pull/442))
- *(skill)* show the start check a close-up of the sheet's edges, and tell a strand from a scratch by its width ([#439](https://github.com/nickderobertis/printobserver/pull/439))

### Fixed

- *(supervisor)* see a resume at once, look again right after it, and give no timed turns while the agent's pause holds ([#437](https://github.com/nickderobertis/printobserver/pull/437))
- *(supervisor)* judge each frame's camera view rather than repeat one result ([#436](https://github.com/nickderobertis/printobserver/pull/436))
## [0.19.0](https://github.com/nickderobertis/printobserver/compare/v0.18.0...v0.19.0) - 2026-12-04

### Added

- *(skill)* show the start check a close-up of the sheet's edges, and tell a strand from a scratch by its width ([#439](https://github.com/nickderobertis/printobserver/pull/439))

### Fixed

- *(supervisor)* see a resume at once, look again right after it, and give no timed turns while the agent's pause holds ([#437](https://github.com/nickderobertis/printobserver/pull/437))
- *(supervisor)* judge each frame's camera view rather than repeat one result ([#436](https://github.com/nickderobertis/printobserver/pull/436))
## [0.18.0](https://github.com/nickderobertis/printobserver/compare/v0.17.0...v0.18.0) - 2026-11-28

### Added

- *(supervisor)* check the camera on the empty sheet before a print, and draw the plan from the first check by that fit ([#423](https://github.com/nickderobertis/printobserver/pull/423))
- *(supervisor)* check that the supervising agent's harness is signed in and can run a turn ([#420](https://github.com/nickderobertis/printobserver/pull/420))
## [0.17.0](https://github.com/nickderobertis/printobserver/compare/v0.16.1...v0.17.0) - 2026-11-28

### Added

- *(supervisor)* recover camera alignment and drift from a shifted view, and say why when the plain frame is shown ([#397](https://github.com/nickderobertis/printobserver/pull/397))

### Fixed

- *(test)* gate the server journeys on their feature again and drive the inconclusive fallback deterministically ([#412](https://github.com/nickderobertis/printobserver/pull/412))
## [0.16.1](https://github.com/nickderobertis/printobserver/compare/v0.16.0...v0.16.1) - 2026-11-26

### Added

- *(supervisor)* [**breaking**] supervise planned filament colour changes ([#384](https://github.com/nickderobertis/printobserver/pull/384))
## [0.16.0](https://github.com/nickderobertis/printobserver/compare/v0.15.5...v0.16.0) - 2026-11-26

### Added

- *(supervisor)* [**breaking**] supervise planned filament colour changes ([#384](https://github.com/nickderobertis/printobserver/pull/384))
## [0.15.5](https://github.com/nickderobertis/printobserver/compare/v0.15.2...v0.15.5) - 2026-11-25

### Fixed

- *(test)* close the print only once the journey's print is open ([#377](https://github.com/nickderobertis/printobserver/pull/377))
## [0.15.2](https://github.com/nickderobertis/printobserver/compare/v0.15.1...v0.15.2) - 2026-11-25

### Fixed

- *(test)* open a composite check's store only once the server has released it ([#375](https://github.com/nickderobertis/printobserver/pull/375))
## [0.15.1](https://github.com/nickderobertis/printobserver/compare/v0.15.0...v0.15.1) - 2026-11-24

### Fixed

- *(supervisor)* pause a print whose parts stopped growing every time ([#368](https://github.com/nickderobertis/printobserver/pull/368))
## [0.15.0](https://github.com/nickderobertis/printobserver/compare/v0.14.4...v0.15.0) - 2026-11-24

### Fixed

- *(agent)* decide each check on its own image, with no look, so a moved part is paused ([#364](https://github.com/nickderobertis/printobserver/pull/364))

### Performance

- *(supervisor)* [**breaking**] cut each check's input tokens, on Claude Code's prompt replaced and oneharness's schema ([#363](https://github.com/nickderobertis/printobserver/pull/363))
## [0.14.4](https://github.com/nickderobertis/printobserver/compare/v0.14.3...v0.14.4) - 2026-11-22

### Fixed

- *(ci)* measure a re-run attempt's check time and job count correctly ([#343](https://github.com/nickderobertis/printobserver/pull/343))
## [0.14.3](https://github.com/nickderobertis/printobserver/compare/v0.14.2...v0.14.3) - 2026-11-22

### Fixed

- *(ci)* measure a re-run attempt's check time and job count correctly ([#343](https://github.com/nickderobertis/printobserver/pull/343))
## [0.14.2](https://github.com/nickderobertis/printobserver/compare/v0.14.1...v0.14.2) - 2026-11-22

### Fixed

- *(server)* issue a held pairing turn every time, so the loaded-material test cannot hang ([#356](https://github.com/nickderobertis/printobserver/pull/356))
## [0.14.1](https://github.com/nickderobertis/printobserver/compare/v0.14.0...v0.14.1) - 2026-11-22

### Fixed

- *(server)* issue a held pairing turn every time, so the loaded-material test cannot hang ([#356](https://github.com/nickderobertis/printobserver/pull/356))
## [0.14.0](https://github.com/nickderobertis/printobserver/compare/v0.13.1...v0.14.0) - 2026-11-21

### Added

- *(supervisor)* compact each print's conversation while idle, and at 200k as a backstop ([#352](https://github.com/nickderobertis/printobserver/pull/352))
- *(supervisor)* give each print check the three-panel image once its alignment passes ([#351](https://github.com/nickderobertis/printobserver/pull/351))
- *(supervisor)* [**breaking**] put each check's frame and facts in its prompt, on a lean harness ([#349](https://github.com/nickderobertis/printobserver/pull/349))
- report Obico scoring as detector status and add bed-clear ([#327](https://github.com/nickderobertis/printobserver/pull/327))
- *(panels)* draw the planned toolpath on the camera frame and compose the three-panel check image ([#346](https://github.com/nickderobertis/printobserver/pull/346))
- *(skill)* start only on a clear bed, naming the sheet from the frame ([#328](https://github.com/nickderobertis/printobserver/pull/328))

### Fixed

- *(server)* compile the api test target without the test-responder feature, so the release sweep builds ([#357](https://github.com/nickderobertis/printobserver/pull/357))

## [0.13.1](https://github.com/nickderobertis/printobserver/compare/v0.12.0...v0.13.1) - 2026-11-16

### Added

- *(context)* tell the agent the layer, height and features it prints ([#329](https://github.com/nickderobertis/printobserver/pull/329))

## [0.13.0](https://github.com/nickderobertis/printobserver/compare/v0.12.0...v0.13.0) - 2026-11-16

### Added

- *(context)* tell the agent the layer, height and features it prints ([#329](https://github.com/nickderobertis/printobserver/pull/329))

## [0.12.0](https://github.com/nickderobertis/printobserver/compare/v0.11.1...v0.12.0) - 2026-11-07

### Added

- *(skill)* prove supervision on real prints replayed as continued conversations ([#326](https://github.com/nickderobertis/printobserver/pull/326))
- *(preflight)* [**breaking**] refuse a start whose material or build sheet is wrong ([#317](https://github.com/nickderobertis/printobserver/pull/317))

## [0.11.1](https://github.com/nickderobertis/printobserver/compare/v0.10.5...v0.11.1) - 2026-11-03

### Added

- *(look)* frames with no print, camera 5xx retries, frames on checks ([#316](https://github.com/nickderobertis/printobserver/pull/316))

## [0.11.0](https://github.com/nickderobertis/printobserver/compare/v0.10.5...v0.11.0) - 2026-11-03

### Added

- *(look)* frames with no print, camera 5xx retries, frames on checks ([#316](https://github.com/nickderobertis/printobserver/pull/316))

## [0.10.1](https://github.com/nickderobertis/printobserver/compare/v0.9.0...v0.10.1) - 2026-10-27

### Added

- *(recover)* move the printer after a failure through a closed, checked recovery vocabulary ([#275](https://github.com/nickderobertis/printobserver/pull/275))

## [0.10.0](https://github.com/nickderobertis/printobserver/compare/v0.9.0...v0.10.0) - 2026-10-27

### Added

- *(recover)* move the printer after a failure through a closed, checked recovery vocabulary ([#275](https://github.com/nickderobertis/printobserver/pull/275))

## [0.9.0](https://github.com/nickderobertis/printobserver/compare/v0.8.1...v0.9.0) - 2026-10-27

### Added

- *(supervision)* [**breaking**] record resets, disconnects, unattended heating, detector outages and blank frames ([#272](https://github.com/nickderobertis/printobserver/pull/272))

## [0.8.1](https://github.com/nickderobertis/printobserver/compare/v0.7.1...v0.8.1) - 2026-10-26

### Added

- *(prints)* close a stale print record by operator command ([#261](https://github.com/nickderobertis/printobserver/pull/261))

## [0.8.0](https://github.com/nickderobertis/printobserver/compare/v0.7.1...v0.8.0) - 2026-10-26

### Added

- *(prints)* close a stale print record by operator command ([#261](https://github.com/nickderobertis/printobserver/pull/261))

## [0.7.1](https://github.com/nickderobertis/printobserver/compare/v0.6.1...v0.7.1) - 2026-10-26

### Added

- *(spools)* [**breaking**] make incoherent spool and charge records unrepresentable ([#260](https://github.com/nickderobertis/printobserver/pull/260))

## [0.7.0](https://github.com/nickderobertis/printobserver/compare/v0.6.1...v0.7.0) - 2026-10-26

### Added

- *(spools)* [**breaking**] make incoherent spool and charge records unrepresentable ([#260](https://github.com/nickderobertis/printobserver/pull/260))

## [0.6.1](https://github.com/nickderobertis/printobserver/compare/v0.5.0...v0.6.1) - 2026-10-26

### Added

- *(watch)* stream the printer's events, filtered, through one watch command ([#258](https://github.com/nickderobertis/printobserver/pull/258))

## [0.6.0](https://github.com/nickderobertis/printobserver/compare/v0.5.0...v0.6.0) - 2026-10-26

### Added

- *(watch)* stream the printer's events, filtered, through one watch command ([#258](https://github.com/nickderobertis/printobserver/pull/258))

## [0.5.0](https://github.com/nickderobertis/printobserver/compare/v0.4.3...v0.5.0) - 2026-10-26

### Fixed

- *(printer)* [**breaking**] refuse malformed replies, keep unknown states and keep bounds across clock steps ([#262](https://github.com/nickderobertis/printobserver/pull/262))

## [0.4.0](https://github.com/nickderobertis/printobserver/compare/v0.3.0...v0.4.0) - 2026-10-12

### Added

- *(spools)* [**breaking**] serve spool commands, printer history and preflight ([#190](https://github.com/nickderobertis/printobserver/pull/190))
- *(octoprint)* read job filament, file tallies and G-code extrusion ([#181](https://github.com/nickderobertis/printobserver/pull/181))
- *(supervision)* charge spools for every print and check them at start ([#182](https://github.com/nickderobertis/printobserver/pull/182))
- *(store)* [**breaking**] persist spools, charges and the printer timeline ([#180](https://github.com/nickderobertis/printobserver/pull/180))
- *(spools)* [**breaking**] declare spool records, events and printer-port reads ([#178](https://github.com/nickderobertis/printobserver/pull/178))
- *(supervision)* observe an active print every two minutes without waiting for a detector alert ([#171](https://github.com/nickderobertis/printobserver/pull/171))
- *(supervisor)* camera looks, one agent per print, and a resume after an adjustment under the detector's pause ([#147](https://github.com/nickderobertis/printobserver/pull/147))

### Fixed

- *(release)* release every crate together in one version group ([#189](https://github.com/nickderobertis/printobserver/pull/189))
- *(api)* [**breaking**] bind each request to its credential and keep only the operator credential's verifier ([#165](https://github.com/nickderobertis/printobserver/pull/165))
- *(prints)* close ended jobs outside turns and open a new record for a later job ([#163](https://github.com/nickderobertis/printobserver/pull/163))
- *(supervisor)* let supervision turns act on Windows through printobserver's own commands ([#146](https://github.com/nickderobertis/printobserver/pull/146))

## [0.3.0](https://github.com/nickderobertis/printobserver/compare/v0.2.0...v0.3.0) - 2026-09-27

### Added

- *(platforms)* bring macOS on Apple silicon up as a first-class platform ([#58](https://github.com/nickderobertis/printobserver/pull/58))
- *(windows)* bring the gate and the printer tier up on Windows ([#57](https://github.com/nickderobertis/printobserver/pull/57))
- *(api)* list prints and adopt the job OctoPrint is running ([#42](https://github.com/nickderobertis/printobserver/pull/42))
- *(server)* [**breaking**] require the documented API credential on every request ([#37](https://github.com/nickderobertis/printobserver/pull/37))
- *(service)* sign the agent's harness in once as the service user ([#38](https://github.com/nickderobertis/printobserver/pull/38))
- *(crates)* [**breaking**] split the crate graph by domain and open the event log ([#29](https://github.com/nickderobertis/printobserver/pull/29))

### Fixed

- *(skill)* [**breaking**] ship the agent skill through gh skill rather than the crate ([#118](https://github.com/nickderobertis/printobserver/pull/118))
