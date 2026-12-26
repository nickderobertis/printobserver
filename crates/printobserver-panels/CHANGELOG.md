# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
## [0.25.0](https://github.com/nickderobertis/printobserver/compare/v0.23.1...v0.25.0) - 2026-12-26

### Added

- *(supervisor)* [**breaking**] let an operator keep a setting for one print, and judge the chamber by its real fans ([#524](https://github.com/nickderobertis/printobserver/pull/524))
- *(supervisor)* [**breaking**] report a resume only once the printer has carried on, and record pauses made elsewhere ([#522](https://github.com/nickderobertis/printobserver/pull/522))

### Fixed

- *(supervisor)* stop reading a dark part in shadow as moved, and measure twice before saying so ([#523](https://github.com/nickderobertis/printobserver/pull/523))
## [0.23.1](https://github.com/nickderobertis/printobserver/compare/v0.23.0...v0.23.1) - 2026-12-22

### Fixed

- *(supervisor)* act on what the server measured, and enlarge the bed's clip corners before a start ([#486](https://github.com/nickderobertis/printobserver/pull/486))
## [0.23.0](https://github.com/nickderobertis/printobserver/compare/v0.22.0...v0.23.0) - 2026-12-22

### Fixed

- *(supervisor)* act on what the server measured, and enlarge the bed's clip corners before a start ([#486](https://github.com/nickderobertis/printobserver/pull/486))
## [0.22.0](https://github.com/nickderobertis/printobserver/compare/v0.20.2...v0.22.0) - 2026-12-22

### Added

- *(supervisor)* [**breaking**] recognise a resume made outside printobserver, and let the print move before judging it ([#481](https://github.com/nickderobertis/printobserver/pull/481))
- *(obico)* find the detector's printer without being told, and check before a print that it is being read ([#479](https://github.com/nickderobertis/printobserver/pull/479))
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

- *(supervisor)* judge each frame's camera view rather than repeat one result ([#436](https://github.com/nickderobertis/printobserver/pull/436))
## [0.19.0](https://github.com/nickderobertis/printobserver/compare/v0.18.0...v0.19.0) - 2026-12-04

### Added

- *(skill)* show the start check a close-up of the sheet's edges, and tell a strand from a scratch by its width ([#439](https://github.com/nickderobertis/printobserver/pull/439))

### Fixed

- *(supervisor)* judge each frame's camera view rather than repeat one result ([#436](https://github.com/nickderobertis/printobserver/pull/436))
## [0.18.0](https://github.com/nickderobertis/printobserver/compare/v0.17.0...v0.18.0) - 2026-11-28

### Added

- *(supervisor)* check the camera on the empty sheet before a print, and draw the plan from the first check by that fit ([#423](https://github.com/nickderobertis/printobserver/pull/423))
## [0.17.0](https://github.com/nickderobertis/printobserver/compare/v0.15.1...v0.17.0) - 2026-11-28

### Added

- *(supervisor)* recover camera alignment and drift from a shifted view, and say why when the plain frame is shown ([#397](https://github.com/nickderobertis/printobserver/pull/397))
## [0.15.1](https://github.com/nickderobertis/printobserver/compare/v0.14.0...v0.15.1) - 2026-11-24

### Fixed

- *(supervisor)* pause a print whose parts stopped growing every time ([#368](https://github.com/nickderobertis/printobserver/pull/368))
## [0.14.0](https://github.com/nickderobertis/printobserver/compare/v0.13.1...v0.14.0) - 2026-11-21

### Added

- *(supervisor)* give each print check the three-panel image once its alignment passes ([#351](https://github.com/nickderobertis/printobserver/pull/351))
- *(supervisor)* [**breaking**] put each check's frame and facts in its prompt, on a lean harness ([#349](https://github.com/nickderobertis/printobserver/pull/349))
- *(panels)* draw the planned toolpath on the camera frame and compose the three-panel check image ([#346](https://github.com/nickderobertis/printobserver/pull/346))
