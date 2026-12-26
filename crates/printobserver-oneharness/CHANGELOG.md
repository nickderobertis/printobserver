# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
## [0.25.0](https://github.com/nickderobertis/printobserver/compare/v0.24.0...v0.25.0) - 2026-12-26

### Added

- *(supervisor)* [**breaking**] let an operator keep a setting for one print, and judge the chamber by its real fans ([#524](https://github.com/nickderobertis/printobserver/pull/524))

### Fixed

- *(supervisor)* stop reading a dark part in shadow as moved, and measure twice before saying so ([#523](https://github.com/nickderobertis/printobserver/pull/523))
## [0.24.0](https://github.com/nickderobertis/printobserver/compare/v0.23.1...v0.24.0) - 2026-12-24

### Fixed

- *(supervisor)* tell the agent the bed is lowered, so a parked printer is not taken for a moved camera ([#489](https://github.com/nickderobertis/printobserver/pull/489))
## [0.23.1](https://github.com/nickderobertis/printobserver/compare/v0.23.0...v0.23.1) - 2026-12-22

### Fixed

- *(supervisor)* act on what the server measured, and enlarge the bed's clip corners before a start ([#486](https://github.com/nickderobertis/printobserver/pull/486))
## [0.23.0](https://github.com/nickderobertis/printobserver/compare/v0.22.0...v0.23.0) - 2026-12-22

### Fixed

- *(supervisor)* act on what the server measured, and enlarge the bed's clip corners before a start ([#486](https://github.com/nickderobertis/printobserver/pull/486))
## [0.22.0](https://github.com/nickderobertis/printobserver/compare/v0.18.0...v0.22.0) - 2026-12-22

### Added

- *(actions)* [**breaking**] read the chamber and heatbreak, warn when they run hot, and let the agent put cooling back ([#483](https://github.com/nickderobertis/printobserver/pull/483))
- *(supervisor)* [**breaking**] recognise a resume made outside printobserver, and let the print move before judging it ([#481](https://github.com/nickderobertis/printobserver/pull/481))
## [0.18.0](https://github.com/nickderobertis/printobserver/compare/v0.17.0...v0.18.0) - 2026-11-28

### Added

- *(supervisor)* check that the supervising agent's harness is signed in and can run a turn ([#420](https://github.com/nickderobertis/printobserver/pull/420))
## [0.17.0](https://github.com/nickderobertis/printobserver/compare/v0.15.0...v0.17.0) - 2026-11-28

### Added

- *(supervisor)* recover camera alignment and drift from a shifted view, and say why when the plain frame is shown ([#397](https://github.com/nickderobertis/printobserver/pull/397))
## [0.15.0](https://github.com/nickderobertis/printobserver/compare/v0.14.0...v0.15.0) - 2026-11-24

### Fixed

- *(agent)* decide each check on its own image, with no look, so a moved part is paused ([#364](https://github.com/nickderobertis/printobserver/pull/364))

### Performance

- *(supervisor)* [**breaking**] cut each check's input tokens, on Claude Code's prompt replaced and oneharness's schema ([#363](https://github.com/nickderobertis/printobserver/pull/363))
## [0.14.0](https://github.com/nickderobertis/printobserver/compare/v0.12.0...v0.14.0) - 2026-11-21

### Added

- *(supervisor)* compact each print's conversation while idle, and at 200k as a backstop ([#352](https://github.com/nickderobertis/printobserver/pull/352))
- *(supervisor)* give each print check the three-panel image once its alignment passes ([#351](https://github.com/nickderobertis/printobserver/pull/351))
- *(supervisor)* [**breaking**] put each check's frame and facts in its prompt, on a lean harness ([#349](https://github.com/nickderobertis/printobserver/pull/349))

## [0.12.0](https://github.com/nickderobertis/printobserver/compare/v0.11.1...v0.12.0) - 2026-11-07

### Added

- *(skill)* prove supervision on real prints replayed as continued conversations ([#326](https://github.com/nickderobertis/printobserver/pull/326))

## [0.9.0](https://github.com/nickderobertis/printobserver/compare/v0.8.1...v0.9.0) - 2026-10-27

### Added

- *(supervision)* [**breaking**] record resets, disconnects, unattended heating, detector outages and blank frames ([#272](https://github.com/nickderobertis/printobserver/pull/272))

## [0.5.0](https://github.com/nickderobertis/printobserver/compare/v0.4.3...v0.5.0) - 2026-10-26

### Fixed

- *(printer)* [**breaking**] refuse malformed replies, keep unknown states and keep bounds across clock steps ([#262](https://github.com/nickderobertis/printobserver/pull/262))

## [0.4.0](https://github.com/nickderobertis/printobserver/compare/v0.3.0...v0.4.0) - 2026-10-12

### Added

- *(supervisor)* camera looks, one agent per print, and a resume after an adjustment under the detector's pause ([#147](https://github.com/nickderobertis/printobserver/pull/147))

### Fixed

- *(api)* [**breaking**] bind each request to its credential and keep only the operator credential's verifier ([#165](https://github.com/nickderobertis/printobserver/pull/165))
- *(supervisor)* let supervision turns act on Windows through printobserver's own commands ([#146](https://github.com/nickderobertis/printobserver/pull/146))

## [0.3.0](https://github.com/nickderobertis/printobserver/compare/v0.2.0...v0.3.0) - 2026-09-27

### Added

- *(platforms)* bring macOS on Apple silicon up as a first-class platform ([#58](https://github.com/nickderobertis/printobserver/pull/58))
- *(windows)* bring the gate and the printer tier up on Windows ([#57](https://github.com/nickderobertis/printobserver/pull/57))
- *(service)* sign the agent's harness in once as the service user ([#38](https://github.com/nickderobertis/printobserver/pull/38))
- *(crates)* [**breaking**] split the crate graph by domain and open the event log ([#29](https://github.com/nickderobertis/printobserver/pull/29))

### Fixed

- *(skill)* [**breaking**] ship the agent skill through gh skill rather than the crate ([#118](https://github.com/nickderobertis/printobserver/pull/118))
