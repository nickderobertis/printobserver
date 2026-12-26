# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
## [0.25.0](https://github.com/nickderobertis/printobserver/compare/v0.22.0...v0.25.0) - 2026-12-26

### Fixed

- *(ci)* build pull request tests as the release budgets do, and stop an unused test helper failing releases ([#527](https://github.com/nickderobertis/printobserver/pull/527))
## [0.22.0](https://github.com/nickderobertis/printobserver/compare/v0.20.2...v0.22.0) - 2026-12-22

### Added

- *(obico)* find the detector's printer without being told, and check before a print that it is being read ([#479](https://github.com/nickderobertis/printobserver/pull/479))
## [0.20.2](https://github.com/nickderobertis/printobserver/compare/v0.20.1...v0.20.2) - 2026-12-06

### Added

- *(frames)* accept lossless PNG camera frames and prove panel 1 on the real banded sign ([#464](https://github.com/nickderobertis/printobserver/pull/464))
## [0.20.1](https://github.com/nickderobertis/printobserver/compare/v0.14.0...v0.20.1) - 2026-12-06

### Added

- *(frames)* accept lossless PNG camera frames and prove panel 1 on the real banded sign ([#464](https://github.com/nickderobertis/printobserver/pull/464))
## [0.14.0](https://github.com/nickderobertis/printobserver/compare/v0.12.0...v0.14.0) - 2026-11-21

### Added

- report Obico scoring as detector status and add bed-clear ([#327](https://github.com/nickderobertis/printobserver/pull/327))

## [0.12.0](https://github.com/nickderobertis/printobserver/compare/v0.11.1...v0.12.0) - 2026-11-07

### Added

- *(skill)* prove supervision on real prints replayed as continued conversations ([#326](https://github.com/nickderobertis/printobserver/pull/326))

## [0.11.1](https://github.com/nickderobertis/printobserver/compare/v0.10.5...v0.11.1) - 2026-11-03

### Added

- *(look)* frames with no print, camera 5xx retries, frames on checks ([#316](https://github.com/nickderobertis/printobserver/pull/316))

## [0.11.0](https://github.com/nickderobertis/printobserver/compare/v0.10.5...v0.11.0) - 2026-11-03

### Added

- *(look)* frames with no print, camera 5xx retries, frames on checks ([#316](https://github.com/nickderobertis/printobserver/pull/316))

## [0.9.0](https://github.com/nickderobertis/printobserver/compare/v0.8.1...v0.9.0) - 2026-10-27

### Added

- *(supervision)* [**breaking**] record resets, disconnects, unattended heating, detector outages and blank frames ([#272](https://github.com/nickderobertis/printobserver/pull/272))

## [0.6.1](https://github.com/nickderobertis/printobserver/compare/v0.5.0...v0.6.1) - 2026-10-26

### Added

- *(watch)* stream the printer's events, filtered, through one watch command ([#258](https://github.com/nickderobertis/printobserver/pull/258))

## [0.6.0](https://github.com/nickderobertis/printobserver/compare/v0.5.0...v0.6.0) - 2026-10-26

### Added

- *(watch)* stream the printer's events, filtered, through one watch command ([#258](https://github.com/nickderobertis/printobserver/pull/258))

## [0.4.3](https://github.com/nickderobertis/printobserver/compare/v0.4.1...v0.4.3) - 2026-10-16

### Fixed

- *(deps)* move rustls past RUSTSEC-2026-0346, 0347 and 0348 ([#235](https://github.com/nickderobertis/printobserver/pull/235))

## [0.4.2](https://github.com/nickderobertis/printobserver/compare/v0.4.1...v0.4.2) - 2026-10-16

### Fixed

- *(deps)* move rustls past RUSTSEC-2026-0346, 0347 and 0348 ([#235](https://github.com/nickderobertis/printobserver/pull/235))

## [0.4.0](https://github.com/nickderobertis/printobserver/compare/v0.3.0...v0.4.0) - 2026-10-12

### Added

- *(supervision)* charge spools for every print and check them at start ([#182](https://github.com/nickderobertis/printobserver/pull/182))
- *(spools)* [**breaking**] declare spool records, events and printer-port reads ([#178](https://github.com/nickderobertis/printobserver/pull/178))
- *(supervisor)* camera looks, one agent per print, and a resume after an adjustment under the detector's pause ([#147](https://github.com/nickderobertis/printobserver/pull/147))

### Fixed

- *(release)* release every crate together in one version group ([#189](https://github.com/nickderobertis/printobserver/pull/189))
- *(prints)* close ended jobs outside turns and open a new record for a later job ([#163](https://github.com/nickderobertis/printobserver/pull/163))

## [0.3.0](https://github.com/nickderobertis/printobserver/compare/v0.2.0...v0.3.0) - 2026-09-27

### Added

- *(windows)* bring the gate and the printer tier up on Windows ([#57](https://github.com/nickderobertis/printobserver/pull/57))
- *(api)* list prints and adopt the job OctoPrint is running ([#42](https://github.com/nickderobertis/printobserver/pull/42))
- *(crates)* [**breaking**] split the crate graph by domain and open the event log ([#29](https://github.com/nickderobertis/printobserver/pull/29))
