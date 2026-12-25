//! What a printer pushes on its own, and the closed set of commands it may be
//! sent.
//!
//! A poll reads the printer's state; some of what matters never shows in one.
//! A firmware reset that lands the machine idle reads exactly like a cancel,
//! and a reset while idle changes nothing a read reports at all. The printer's
//! own push channel says so, and [`PrinterPush`] is that channel's vocabulary
//! here: what [`PrinterPort::push_events`](crate::PrinterPort::push_events)
//! answers.
//!
//! [`PrinterCommand`] is the other direction: the only commands
//! [`PrinterPort::send_command`](crate::PrinterPort::send_command) takes. It is
//! a closed vocabulary rather than a line, so nothing a caller writes reaches a
//! machine through it; each adapter renders a variant to its own line.
//! [`AxisPosition`] is what
//! [`PrinterPort::read_position`](crate::PrinterPort::read_position) answers.

use core::pin::Pin;
use core::task::{Context, Poll};

use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};

use crate::chamber::ChamberFanMode;

/// A stream of values that arrive one at a time, asynchronously.
///
/// The one shape [`PrinterPort::push_events`](crate::PrinterPort::push_events)
/// answers in, declared here so that this port depends on nothing but the type
/// crate. It is the same contract as the ecosystem's own `Stream`: `Ready(None)`
/// is the end, after which nothing more arrives.
pub trait Stream {
    /// What the stream yields.
    type Item;

    /// Take the next value when one has arrived, `Ready(None)` at the end, or
    /// `Pending` — having arranged for the context's waker to be woken when
    /// either is ready.
    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>>;
}

/// A stream this port answers, in the one shape a trait object can carry.
pub type BoxStream<'a, T> = Pin<Box<dyn Stream<Item = T> + Send + 'a>>;

/// One thing a printer pushed on its own.
#[derive(Debug, Clone, PartialEq)]
pub enum PrinterPush {
    /// The printer reset: its firmware restarted, and every state it held —
    /// the job, the position, the heaters — is gone.
    Reset,
    /// The printer reported an error.
    Error {
        /// What kind of error the source reported.
        reason: PrinterErrorReason,
    },
    /// One line of the printer's terminal, as the source shows it.
    Log {
        /// The line.
        line: String,
    },
    /// What one terminal line said the printer did, read by the adapter that
    /// knows its source's and its firmware's wording: pushed after that
    /// line's [`PrinterPush::Log`]. A line it reads nothing from pushes none.
    Terminal {
        /// What the line said.
        fact: TerminalFact,
    },
}

/// What one line of a printer's terminal says the printer did, in words that
/// name no source and no firmware.
///
/// The adapter alone knows how a line is spelled; everything above it reads
/// one of these. The set grows one variant at a time, as a reader needs a
/// line kind, and a line of a kind not here is no fact at all.
#[derive(Debug, Clone, PartialEq)]
pub enum TerminalFact {
    /// The extruder's motor stalled, and the firmware stopped the print at
    /// its own screen for a person: it parks the head, waits there, and runs
    /// nothing it is sent until somebody continues it.
    ExtruderStall,
    /// The firmware asked its host to pause the print.
    PauseRequested,
    /// The firmware asked its host to resume the print.
    ResumeRequested,
    /// The firmware said it is busy, still inside a command it has not
    /// finished, which it says again every few seconds while it waits.
    Busy,
    /// The firmware reported where the head is.
    Position(AxisPosition),
    /// The firmware reported its temperatures, naming the chamber or the
    /// heatbreak or both: a report naming neither is no fact.
    Temperatures(TemperatureReport),
    /// The host sent the printer a speed, a flow, a nozzle target or input
    /// shaping, or dropped one rather than send it: whoever asked for it, this
    /// program, the print's own file or anybody else.
    Setting {
        /// What the command sets.
        command: SettingCommand,
        /// Whether it went out, or why it did not.
        sent: CommandSent,
    },
    /// The host sent the printer the firmware's own pause, which a firmware
    /// that takes it holds itself, keeping its nozzle's target and heating
    /// back to it before it moves again.
    FirmwarePauseSent,
    /// The host sent the printer the firmware's own resume, which a firmware
    /// holding its own pause answers by asking its host to resume once it has
    /// heated up and moved back over the print.
    FirmwareResumeSent,
    /// The host sent the printer a chamber command, or dropped one rather than
    /// send it: whoever asked for it, the print's own file or anybody else.
    Chamber {
        /// What the command asks of the chamber.
        command: ChamberCommand,
        /// Whether it went out, or why it did not.
        sent: CommandSent,
    },
}

/// The chamber's and the heatbreak's part of one temperature report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TemperatureReport {
    /// The chamber's temperature, in degrees Celsius, when the report names
    /// it. The report carries no chamber target.
    pub chamber_actual_c: Option<f64>,
    /// The heatbreak's temperature and its target, when the report names it.
    pub heatbreak: Option<HeaterReading>,
}

/// One heater's temperature and target, as a report states the pair.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeaterReading {
    /// The temperature, in degrees Celsius.
    pub actual_c: f64,
    /// The target, in degrees Celsius.
    pub target_c: f64,
}

/// What one chamber command asks of the chamber.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChamberCommand {
    /// Drive the chamber towards a target, in degrees Celsius; zero turns the
    /// target off.
    Target {
        /// The target.
        target_c: f64,
    },
    /// Run the chamber's fans in one mode.
    Fans {
        /// The mode.
        mode: ChamberFanMode,
    },
}

/// What one setting command sets: the speed, the flow, a nozzle's target, or
/// input shaping.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SettingCommand {
    /// The speed, as a percentage of the file's own.
    Speed {
        /// The speed, in percent.
        percent: f64,
    },
    /// The flow, as a percentage of the file's own.
    Flow {
        /// The flow, in percent.
        percent: f64,
    },
    /// One tool's nozzle target.
    NozzleTarget {
        /// The tool.
        tool: i64,
        /// The target, in degrees Celsius.
        target_c: f64,
    },
    /// Input shaping, as one command sets it.
    InputShaping(InputShaping),
}

/// The axis an input shaping command shapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ShapedAxis {
    /// X.
    X,
    /// Y.
    Y,
}

impl Sample for ShapedAxis {
    fn sample_full() -> Self {
        Self::X
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::Y]
    }
}

/// Input shaping as one command sets it: the axis it names, when it names
/// one, and each value it gives. A value it does not give is left as the
/// firmware holds it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct InputShaping {
    /// The axis; absent when the command names none, which shapes both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axis: Option<ShapedAxis>,
    /// The shaper's type, as the firmware numbers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shaper: Option<u8>,
    /// The frequency, in hertz.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency_hz: Option<f64>,
    /// The damping ratio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damping: Option<f64>,
}

impl InputShaping {
    /// Whether every value the command gives is one a shaper can hold: a
    /// frequency above zero, and a damping ratio from zero up to but not
    /// including one, since a shaper's timing is drawn from the square root
    /// of one less its square. A value left out is no value given.
    #[must_use]
    pub fn in_domain(&self) -> bool {
        let frequency = self
            .frequency_hz
            .is_none_or(|hz| hz.is_finite() && hz > 0.0);
        let damping = self
            .damping
            .is_none_or(|ratio| ratio.is_finite() && (0.0..1.0).contains(&ratio));
        frequency && damping
    }
}

impl Sample for InputShaping {
    fn sample_full() -> Self {
        Self {
            axis: Some(ShapedAxis::X),
            shaper: Some(2),
            frequency_hz: Some(49.4),
            damping: Some(0.04),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            axis: None,
            shaper: None,
            frequency_hz: None,
            damping: None,
        }
    }
}

/// Whether a command the host was given went out to the printer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandSent {
    /// It went out.
    Sent,
    /// The host dropped it, and said why in its own words.
    Dropped {
        /// Why, as the host said it.
        why: String,
    },
}

/// What kind of error a printer pushed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrinterErrorReason {
    /// The printer's own firmware reported it: a thermal runaway, a kill, a
    /// halt. What ends a print `failed`.
    Firmware,
    /// Anything else the source reported, in its own word for it: a resend it
    /// could not satisfy, the host losing the line.
    Other(String),
}

/// A command a printer may be sent: a closed vocabulary, each variant rendered
/// by the adapter to its own line.
///
/// Every number a variant carries is a distance or a place in millimetres that
/// policy has already ruled on; no variant carries text.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PrinterCommand {
    /// Report where the print head is. The answer arrives on the push channel.
    ReportPosition,
    /// Move the print head along Z by a distance from where it is, in
    /// millimetres: positive moves Z up the axis, negative down it.
    MoveZ {
        /// How far, in millimetres, signed along the axis.
        mm: f64,
    },
    /// Move the print head to a place in X and Y, in millimetres, leaving Z
    /// where it is.
    MoveXy {
        /// Where in X.
        x_mm: f64,
        /// Where in Y.
        y_mm: f64,
    },
    /// Home the axes named.
    Home {
        /// Which axes.
        axes: HomeAxes,
    },
    /// Set input shaping to the values one command of the print's own file
    /// gave it.
    InputShaping(InputShaping),
}

/// Which axes a [`PrinterCommand::Home`] homes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeAxes {
    /// X and Y, leaving Z where it is.
    Xy,
    /// Z alone.
    Z,
}

/// Where the print head is, in millimetres, as the printer reported it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisPosition {
    /// X.
    pub x: f64,
    /// Y.
    pub y: f64,
    /// Z.
    pub z: f64,
}
