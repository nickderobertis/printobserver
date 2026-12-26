# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
## [0.25.0](https://github.com/nickderobertis/printobserver/compare/v0.24.0...v0.25.0) - 2026-12-26

### Added

- *(supervisor)* [**breaking**] let an operator keep a setting for one print, and judge the chamber by its real fans ([#524](https://github.com/nickderobertis/printobserver/pull/524))
- *(supervisor)* [**breaking**] report a resume only once the printer has carried on, and record pauses made elsewhere ([#522](https://github.com/nickderobertis/printobserver/pull/522))
## [0.24.0](https://github.com/nickderobertis/printobserver/compare/v0.22.0...v0.24.0) - 2026-12-24

### Added

- *(supervisor)* [**breaking**] check a print before it resumes, and put back what a pause may have reset ([#492](https://github.com/nickderobertis/printobserver/pull/492))
- *(supervisor)* [**breaking**] correct a quality loss instead of pausing for it, and let a person's decision stand ([#490](https://github.com/nickderobertis/printobserver/pull/490))
## [0.22.0](https://github.com/nickderobertis/printobserver/compare/v0.21.1...v0.22.0) - 2026-12-22

### Added

- *(actions)* [**breaking**] read the chamber and heatbreak, warn when they run hot, and let the agent put cooling back ([#483](https://github.com/nickderobertis/printobserver/pull/483))
## [0.21.1](https://github.com/nickderobertis/printobserver/compare/v0.21.0...v0.21.1) - 2026-12-21

### Added

- *(supervisor)* [**breaking**] recognise a stop the printer made itself, tell the person at once and remind them ([#478](https://github.com/nickderobertis/printobserver/pull/478))
## [0.21.0](https://github.com/nickderobertis/printobserver/compare/v0.15.5...v0.21.0) - 2026-12-21

### Added

- *(supervisor)* [**breaking**] recognise a stop the printer made itself, tell the person at once and remind them ([#478](https://github.com/nickderobertis/printobserver/pull/478))
## [0.15.5](https://github.com/nickderobertis/printobserver/compare/v0.14.4...v0.15.5) - 2026-11-25

### Fixed

- *(test)* close the print only once the journey's print is open ([#377](https://github.com/nickderobertis/printobserver/pull/377))
## [0.14.4](https://github.com/nickderobertis/printobserver/compare/v0.14.3...v0.14.4) - 2026-11-22

### Fixed

- *(ci)* measure a re-run attempt's check time and job count correctly ([#343](https://github.com/nickderobertis/printobserver/pull/343))
## [0.14.3](https://github.com/nickderobertis/printobserver/compare/v0.14.2...v0.14.3) - 2026-11-22

### Fixed

- *(ci)* measure a re-run attempt's check time and job count correctly ([#343](https://github.com/nickderobertis/printobserver/pull/343))
## [0.14.2](https://github.com/nickderobertis/printobserver/compare/v0.14.1...v0.14.2) - 2026-11-22

### Fixed

- *(server)* issue a held pairing turn every time, so the loaded-material test cannot hang ([#356](https://github.com/nickderobertis/printobserver/pull/356))
## [0.14.1](https://github.com/nickderobertis/printobserver/compare/v0.13.1...v0.14.1) - 2026-11-22

### Fixed

- *(server)* issue a held pairing turn every time, so the loaded-material test cannot hang ([#356](https://github.com/nickderobertis/printobserver/pull/356))

## [0.13.1](https://github.com/nickderobertis/printobserver/compare/v0.12.0...v0.13.1) - 2026-11-16

### Added

- *(context)* tell the agent the layer, height and features it prints ([#329](https://github.com/nickderobertis/printobserver/pull/329))

## [0.13.0](https://github.com/nickderobertis/printobserver/compare/v0.12.0...v0.13.0) - 2026-11-16

### Added

- *(context)* tell the agent the layer, height and features it prints ([#329](https://github.com/nickderobertis/printobserver/pull/329))

## [0.12.0](https://github.com/nickderobertis/printobserver/compare/v0.11.1...v0.12.0) - 2026-11-07

### Added

- *(preflight)* [**breaking**] refuse a start whose material or build sheet is wrong ([#317](https://github.com/nickderobertis/printobserver/pull/317))

## [0.10.1](https://github.com/nickderobertis/printobserver/compare/v0.9.0...v0.10.1) - 2026-10-27

### Added

- *(recover)* move the printer after a failure through a closed, checked recovery vocabulary ([#275](https://github.com/nickderobertis/printobserver/pull/275))

## [0.10.0](https://github.com/nickderobertis/printobserver/compare/v0.9.0...v0.10.0) - 2026-10-27

### Added

- *(recover)* move the printer after a failure through a closed, checked recovery vocabulary ([#275](https://github.com/nickderobertis/printobserver/pull/275))

## [0.9.0](https://github.com/nickderobertis/printobserver/compare/v0.8.1...v0.9.0) - 2026-10-27

### Added

- *(supervision)* [**breaking**] record resets, disconnects, unattended heating, detector outages and blank frames ([#272](https://github.com/nickderobertis/printobserver/pull/272))

## [0.5.0](https://github.com/nickderobertis/printobserver/compare/v0.4.3...v0.5.0) - 2026-10-26

### Fixed

- *(printer)* [**breaking**] refuse malformed replies, keep unknown states and keep bounds across clock steps ([#262](https://github.com/nickderobertis/printobserver/pull/262))

## [0.4.0](https://github.com/nickderobertis/printobserver/compare/v0.3.0...v0.4.0) - 2026-10-12

### Added

- *(octoprint)* read job filament, file tallies and G-code extrusion ([#181](https://github.com/nickderobertis/printobserver/pull/181))
- *(spools)* [**breaking**] declare spool records, events and printer-port reads ([#178](https://github.com/nickderobertis/printobserver/pull/178))

### Fixed

- *(release)* release every crate together in one version group ([#189](https://github.com/nickderobertis/printobserver/pull/189))

## [0.3.0](https://github.com/nickderobertis/printobserver/compare/v0.2.0...v0.3.0) - 2026-09-27

### Added

- *(windows)* bring the gate and the printer tier up on Windows ([#57](https://github.com/nickderobertis/printobserver/pull/57))
- *(crates)* [**breaking**] split the crate graph by domain and open the event log ([#29](https://github.com/nickderobertis/printobserver/pull/29))
