//! After a resume, printobserver — and only printobserver — puts back what the
//! stop may have reset, and says exactly what it sent; before a resume made
//! through it, it checks that the printer is ready.
//!
//! # Why anything is put back
//!
//! Read from Prusa's firmware 6.8.1 source and not tested on a printer: when
//! serial data stops for 5 seconds during a print, the firmware ends the print
//! internally (`finalize_print()`), which clears the chamber's target, returns
//! the chamber fans to automatic and re-initialises input shaping. Its own
//! pause (`M601`) does not take that path, and on its resume it restores the
//! speed, the part fan and the nozzle itself. So an `OctoPrint` whose pause
//! script sends `M601` should lose nothing, and one without it should lose all
//! three. Putting back a value that was never lost changes nothing, so this
//! works either way.
//!
//! # What is put back
//!
//! After each `print_resumed`, once the print counts as moving
//! ([`crate::resumes`], "Time to move") — and, for a print with a printer stop
//! open, once that stop has ended — one putting back runs, as `system`. Sent any
//! earlier, a command waits behind a printer still heating up, and nothing shows
//! it going out in time. It runs on a thread of its own, so nothing it waits for
//! holds up another resume or a bounded change that runs out. It sends:
//!
//! * the standing chamber target and fan mode, as `restore_chamber` chooses
//!   them, except that a fan percentage the agent set, still standing, goes
//!   back as it was;
//! * the flow percentage last sent through `OctoPrint` in this print, if any
//!   was;
//! * the speed percentage last sent, if any was, together with the nozzle
//!   target that belongs to it, by the speed rule ([`crate::nozzle_follow`]):
//!   a person's own nozzle target, still standing, wins, and a lower one the
//!   agent set, still standing, is kept; a material with no entry keeps the
//!   target that stood. For a higher speed that needs a hotter nozzle the
//!   nozzle goes first and the speed only once the nozzle reads within
//!   [`NOZZLE_WITHIN_C`] of its target; for a lower one the speed goes first;
//! * a nozzle target a person or the agent set, still standing, when no speed
//!   was sent. One only the file set is not sent: read from the firmware's
//!   source and not tested on a printer, the printer puts that back itself;
//! * input shaping, only where the file itself sets it, with its own values.
//!
//! What stands is [`crate::standing`]'s and [`crate::chamber`]'s: for every
//! setting the one sent last, whoever sent it. A change made on the printer's
//! own screen is not visible here: when nothing was sent through `OctoPrint`
//! nothing is sent again, so it survives; when both happened, the one sent
//! through `OctoPrint` is put back.
//!
//! # A change that runs out while the print stands still
//!
//! A bounded change that runs out while the print is stopped or paused, or
//! resumed and not yet moving, sends nothing to the printer
//! ([`Supervisor::defer_lapsed`]): the print starts again as it stopped. Once
//! it moves, each change that ran out is ended, and what is put back is what
//! stands by then. One that runs out while the putting back runs is ended as
//! that is done.
//!
//! # What is recorded
//!
//! One [`ResumeRestoredPayload`] for each resume, once its last item is
//! settled. An item is what was seen of it and no more: `sent` once
//! `OctoPrint`'s terminal showed it going out; `dropped` once it showed
//! `OctoPrint` dropping it; `not_seen` when it showed neither within the wait
//! [`SENT_WAIT`] states, or could not be read; and `failed` when `OctoPrint`
//! refused the request or did not answer it — a chamber target with no heated
//! chamber in its profile among them.
//!
//! The nozzle and the chamber it states were read after the print counted as
//! moving, which is its `moved_on_at`: a chamber that gave no reading since is
//! not known. `nozzle_ready_at` is when the nozzle was first read ready since
//! the resume, by the rule the check before one uses.
//!
//! # The check before
//!
//! [`Supervisor::check_resume`] answers whether the active print is ready to
//! resume, and an operator's resume is refused
//! [`RejectionReason::NozzleNotReady`] when its nozzle is cold under a pause
//! the firmware does not hold itself. printobserver sends no heat before a
//! resume.
//!
//! # What is remembered
//!
//! The standing settings are not stored. After printobserver restarts during a
//! print, nothing set before the restart is put back, and the check and the
//! record each say so and name what to check.

use core::fmt::Write as _;
use core::time::Duration;

use printobserver_printer_api::{
    Adjustable, ChamberFanMode, InputShaping, JobSnapshot, PauseTransition, PrinterError,
    PrinterSnapshot, PrinterState, ShapedAxis,
};
use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::{EventBody, EventId, EventPayload, PrintId, Timestamp};

use crate::chamber::CommandOrigin;
use crate::clock::seconds_between;
use crate::error::CoreError;
use crate::kinds::{PrinterStopCause, PrinterStopHolder};
use crate::nozzle_follow::{NOZZLE_WITHIN_C, nozzle_drop_c, nozzle_for_speed};
use crate::planned::position_of;
use crate::records::{InterventionId, InterventionOutcome, RejectionReason};
use crate::standing::{Owed, Setting, Shown};
use crate::supervisor::{Decided, IssuedAs, Supervisor};

pub use crate::chamber::SENT_WAIT;

/// How far over its standing target the chamber may read and still be ready
/// for a resume, in degrees Celsius.
pub const CHAMBER_READY_OVER_C: f64 = 4.0;

/// How long a stop has to last before a check names what to look for on the
/// part.
pub const LONG_STOP: Duration = Duration::from_secs(10 * 60);

/// What a resume puts back.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum RestoredSetting {
    /// The chamber's target.
    ChamberTarget,
    /// How the chamber's fans run.
    ChamberFans,
    /// The flow, as a percentage of the file's own.
    Flow,
    /// The speed, as a percentage of the file's own.
    Speed,
    /// Tool 0's nozzle target.
    Nozzle,
    /// Input shaping.
    InputShaping,
}

impl Sample for RestoredSetting {
    fn sample_full() -> Self {
        Self::Speed
    }

    fn sample_alternates() -> Vec<Self> {
        vec![
            Self::ChamberTarget,
            Self::ChamberFans,
            Self::Flow,
            Self::Nozzle,
            Self::InputShaping,
        ]
    }
}

/// Whose value is put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum RestoredSource {
    /// The print's own file.
    File,
    /// A person: through printobserver, or any other command that went
    /// through `OctoPrint`.
    Operator,
    /// The supervising agent.
    Agent,
    /// The speed rule, for a nozzle target it gave the speed put back.
    SpeedRule,
}

impl Sample for RestoredSource {
    fn sample_full() -> Self {
        Self::Operator
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::File, Self::Agent, Self::SpeedRule]
    }
}

/// A temperature put back, in degrees Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct RestoredCelsius {
    /// The temperature.
    pub celsius: f64,
}

impl Sample for RestoredCelsius {
    fn sample_full() -> Self {
        Self { celsius: 245.0 }
    }
}

/// A percentage put back: of the file's own speed or flow.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct RestoredPercent {
    /// The percentage.
    pub percent: f64,
}

impl Sample for RestoredPercent {
    fn sample_full() -> Self {
        Self { percent: 80.0 }
    }
}

/// How the chamber's fans are put back to run.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum RestoredFans {
    /// Handed back to the firmware.
    Automatic,
    /// At a percentage of their full speed.
    Percent(f64),
}

impl Sample for RestoredFans {
    fn sample_full() -> Self {
        Self::Percent(80.0)
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::Automatic]
    }
}

/// Input shaping put back, as the file set it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct RestoredShaping {
    /// The file's own command.
    pub input_shaping: InputShaping,
}

impl Sample for RestoredShaping {
    fn sample_full() -> Self {
        Self {
            input_shaping: InputShaping::sample_full(),
        }
    }
}

/// One setting a resume puts back, and its value, whose form is that
/// setting's own: `setting` names it and `value` carries the value.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    tag = "setting",
    content = "value",
    rename_all = "snake_case"
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum Restored {
    /// The chamber's target.
    ChamberTarget(RestoredCelsius),
    /// How the chamber's fans run.
    ChamberFans(RestoredFans),
    /// The flow, as a percentage of the file's own.
    Flow(RestoredPercent),
    /// The speed, as a percentage of the file's own.
    Speed(RestoredPercent),
    /// Tool 0's nozzle target.
    Nozzle(RestoredCelsius),
    /// Input shaping.
    InputShaping(RestoredShaping),
}

impl Restored {
    /// Which setting it puts back.
    #[must_use]
    pub const fn setting(&self) -> RestoredSetting {
        match self {
            Self::ChamberTarget(_) => RestoredSetting::ChamberTarget,
            Self::ChamberFans(_) => RestoredSetting::ChamberFans,
            Self::Flow(_) => RestoredSetting::Flow,
            Self::Speed(_) => RestoredSetting::Speed,
            Self::Nozzle(_) => RestoredSetting::Nozzle,
            Self::InputShaping(_) => RestoredSetting::InputShaping,
        }
    }
}

impl Sample for Restored {
    fn sample_full() -> Self {
        Self::Speed(RestoredPercent::sample_full())
    }

    fn sample_alternates() -> Vec<Self> {
        vec![
            Self::ChamberTarget(RestoredCelsius { celsius: 35.0 }),
            Self::ChamberFans(RestoredFans::Automatic),
            Self::ChamberFans(RestoredFans::Percent(80.0)),
            Self::Flow(RestoredPercent { percent: 95.0 }),
            Self::Nozzle(RestoredCelsius::sample_full()),
            Self::InputShaping(RestoredShaping::sample_full()),
        ]
    }
}

/// What became of one item a resume put back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum RestoreOutcome {
    /// `OctoPrint`'s terminal showed the command go out.
    Sent,
    /// `OctoPrint`'s terminal showed it dropping the command.
    Dropped {
        /// Why, as `OctoPrint` said it.
        reason: String,
    },
    /// `OctoPrint` took the command, and its terminal showed it neither going
    /// out nor dropped, or could not be read: whether it reached the printer
    /// is not known.
    NotSeen {
        /// Why nothing was seen of it.
        reason: String,
    },
    /// `OctoPrint` refused it, or did not answer.
    Failed {
        /// Why.
        reason: String,
    },
}

impl RestoreOutcome {
    /// Why it is not known to have reached the printer, when it is not.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Sent => None,
            Self::Dropped { reason } | Self::NotSeen { reason } | Self::Failed { reason } => {
                Some(reason)
            }
        }
    }
}

impl Sample for RestoreOutcome {
    fn sample_full() -> Self {
        Self::Sent
    }

    fn sample_alternates() -> Vec<Self> {
        vec![
            Self::Dropped {
                reason: "OctoPrint did not send the chamber target of 35 °C: printer profile \
                         has no heated chamber"
                    .to_owned(),
            },
            Self::NotSeen {
                reason: "OctoPrint's terminal showed the flow of 95% neither going out nor \
                         dropped within 5s"
                    .to_owned(),
            },
            Self::Failed {
                reason: "the printer refused the request with 409: Printer is not operational"
                    .to_owned(),
            },
        ]
    }
}

/// One item a resume will put back, before it is sent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde")]
#[schemars(crate = "printobserver_types::schemars")]
pub struct PlannedRestore {
    /// What it puts back, and the value, flattened into this item's own
    /// `setting` and `value`.
    #[serde(flatten)]
    pub restored: Restored,
    /// Whose value it is.
    pub source: RestoredSource,
    /// Why it has that value, in one sentence; absent when its source says
    /// it all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Sample for PlannedRestore {
    fn sample_full() -> Self {
        Self {
            restored: Restored::Nozzle(RestoredCelsius { celsius: 240.0 }),
            source: RestoredSource::SpeedRule,
            note: Some("PETG at 60% speed prints 10 C cooler than the file's 250 C.".to_owned()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            restored: Restored::Flow(RestoredPercent { percent: 95.0 }),
            source: RestoredSource::Operator,
            note: None,
        }
    }
}

/// One item a resume put back, and what became of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde")]
#[schemars(crate = "printobserver_types::schemars")]
pub struct RestoredItem {
    /// What it put back, and the value, flattened into this item's own
    /// `setting` and `value`.
    #[serde(flatten)]
    pub restored: Restored,
    /// Whose value it is.
    pub source: RestoredSource,
    /// What became of it.
    pub outcome: RestoreOutcome,
    /// Why it has that value, in one sentence; absent when its source says
    /// it all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Sample for RestoredItem {
    fn sample_full() -> Self {
        let planned = PlannedRestore::sample_full();
        Self {
            restored: planned.restored,
            source: planned.source,
            outcome: RestoreOutcome::Sent,
            note: planned.note,
        }
    }

    fn sample_minimal() -> Self {
        let planned = PlannedRestore::sample_minimal();
        Self {
            restored: planned.restored,
            source: planned.source,
            outcome: RestoreOutcome::Sent,
            note: None,
        }
    }
}

/// A heater's reading against the target it is judged by.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(
    crate = "printobserver_types::schemars",
    transform = crate::gcode_index::null_is_sent
)]
pub struct HeaterReadiness {
    /// What it reads, in degrees Celsius; `null` when it gave no reading.
    pub actual_c: Option<f64>,
    /// The target it is judged by, in degrees Celsius; `null` when there is
    /// none.
    pub target_c: Option<f64>,
    /// Whether it is ready: a reading missing does not hold anything back.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    #[schemars(extend("x-two-valued-fact" = true))]
    pub ready: bool,
}

impl Sample for HeaterReadiness {
    fn sample_full() -> Self {
        Self {
            actual_c: Some(39.0),
            target_c: Some(35.0),
            ready: true,
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            actual_c: None,
            target_c: None,
            ready: true,
        }]
    }
}

/// The nozzle, as a check before a resume judges it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(
    crate = "printobserver_types::schemars",
    transform = crate::gcode_index::null_is_sent
)]
pub struct NozzleReadiness {
    /// What it reads, in degrees Celsius; `null` when it gave no reading.
    pub actual_c: Option<f64>,
    /// The target the print starts again with, in degrees Celsius: the lower
    /// of the one held when the print stopped and the one to be put back;
    /// `null` when neither is known.
    pub target_c: Option<f64>,
    /// Whether it reads no more than 5 °C below that target.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    #[schemars(extend("x-two-valued-fact" = true))]
    pub ready: bool,
    /// Whether its heater is off: the printer reports its target at 0 °C.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    #[schemars(extend("x-two-valued-fact" = true))]
    pub heater_off: bool,
    /// Whether the printer heats it back to its own target before it moves:
    /// at its own screen, and under a pause the firmware is known to hold.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    #[schemars(extend("x-two-valued-fact" = true))]
    pub reheats_itself: bool,
}

impl Sample for NozzleReadiness {
    fn sample_full() -> Self {
        Self {
            actual_c: Some(150.0),
            target_c: Some(240.0),
            ready: false,
            heater_off: true,
            reheats_itself: true,
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            actual_c: None,
            target_c: None,
            ready: true,
            heater_off: false,
            reheats_itself: false,
        }]
    }
}

/// What a person does next about a resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ResumeNextStep {
    /// Resume it: an operator's approved resume is sent.
    Resume,
    /// Continue it at the printer's own screen, which holds it.
    ContinueAtPrinter,
    /// Wait: `OctoPrint` is part-way into or out of a pause, or the print is
    /// not paused at all.
    Wait,
    /// Warm the nozzle first, at the printer or in `OctoPrint`.
    WarmNozzleFirst,
}

impl Sample for ResumeNextStep {
    fn sample_full() -> Self {
        Self::Resume
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::ContinueAtPrinter, Self::Wait, Self::WarmNozzleFirst]
    }
}

/// What stopped a print.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum StoppedBy {
    /// The supervising agent's pause.
    Agent,
    /// An operator's pause through printobserver.
    Operator,
    /// printobserver's own pause.
    Printobserver,
    /// The failure detector's pause.
    FailureDetector,
    /// The printer stopped itself.
    Printer,
    /// A pause made outside printobserver.
    Outside,
}

impl Sample for StoppedBy {
    fn sample_full() -> Self {
        Self::Printer
    }

    fn sample_alternates() -> Vec<Self> {
        vec![
            Self::Agent,
            Self::Operator,
            Self::Printobserver,
            Self::FailureDetector,
            Self::Outside,
        ]
    }
}

/// What holds a stopped print.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ResumeHolder {
    /// The printer's own screen.
    PrinterScreen,
    /// `OctoPrint`'s pause.
    Octoprint,
    /// The firmware's own pause, which it is known to hold.
    Firmware,
}

impl Sample for ResumeHolder {
    fn sample_full() -> Self {
        Self::Octoprint
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::PrinterScreen, Self::Firmware]
    }
}

/// One thing a check before a resume found.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ResumeReason {
    /// The printer's own screen holds the print.
    HeldAtPrinterScreen,
    /// `OctoPrint` is part-way into or out of a pause.
    PauseStateChanging {
        /// Which way.
        state: PauseTransition,
    },
    /// The print is not paused.
    NotPaused,
    /// The nozzle reads more than 5 °C below its target.
    NozzleCold {
        /// What it reads, in degrees Celsius, when it gave a reading.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actual_c: Option<f64>,
        /// Its target, in degrees Celsius.
        target_c: f64,
    },
    /// The nozzle's heater is off.
    NozzleHeaterOff,
    /// The chamber reads more than 4 °C over its target. It holds no resume
    /// back.
    ChamberHot {
        /// What it reads, in degrees Celsius.
        actual_c: f64,
        /// Its target, in degrees Celsius.
        target_c: f64,
    },
    /// printobserver restarted during the print, so nothing set before that
    /// is put back.
    SettingsBeforeRestartUnknown,
}

impl Sample for ResumeReason {
    fn sample_full() -> Self {
        Self::ChamberHot {
            actual_c: 40.0,
            target_c: 35.0,
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![
            Self::HeldAtPrinterScreen,
            Self::PauseStateChanging {
                state: PauseTransition::Pausing,
            },
            Self::NotPaused,
            Self::NozzleCold {
                actual_c: Some(150.0),
                target_c: 240.0,
            },
            Self::NozzleCold {
                actual_c: None,
                target_c: 240.0,
            },
            Self::NozzleHeaterOff,
            Self::SettingsBeforeRestartUnknown,
        ]
    }
}

/// Whether the active print is ready to resume, and what a resume puts back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(
    crate = "printobserver_types::schemars",
    transform = crate::gcode_index::null_is_sent
)]
pub struct ResumeCheck {
    /// Whether a resume sent now goes through.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    #[schemars(extend("x-two-valued-fact" = true))]
    pub ready: bool,
    /// What a person does next.
    pub next_step: ResumeNextStep,
    /// That, in plain words for a person.
    pub message: String,
    /// How long the print has stood still, in whole seconds; `null` when it
    /// is not stopped.
    pub paused_s: Option<i64>,
    /// What stopped it; `null` when nothing is known to have.
    pub stopped_by: Option<StoppedBy>,
    /// What holds it; `null` when nothing does.
    pub held_by: Option<ResumeHolder>,
    /// What the check found, each a reason the answer is what it is.
    pub reasons: Vec<ResumeReason>,
    /// The nozzle.
    pub nozzle: NozzleReadiness,
    /// The chamber, against the target the chamber warning judges it by; a
    /// chamber with no reading does not hold a resume back.
    pub chamber: HeaterReadiness,
    /// What a resume puts back once the print moves, in the order it is sent.
    pub will_restore: Vec<PlannedRestore>,
    /// What a person should check on the part after this stop.
    pub look_for: Vec<String>,
}

impl Sample for ResumeCheck {
    fn sample_full() -> Self {
        Self {
            ready: true,
            next_step: ResumeNextStep::Resume,
            message: "Clear the heater message on the printer's screen; the printer warms its \
                      nozzle back to 240 C by itself once the resume is sent, before it moves."
                .to_owned(),
            paused_s: Some(1_800),
            stopped_by: Some(StoppedBy::Printer),
            held_by: Some(ResumeHolder::Firmware),
            reasons: vec![ResumeReason::NozzleHeaterOff],
            nozzle: NozzleReadiness::sample_full(),
            chamber: HeaterReadiness::sample_full(),
            will_restore: vec![PlannedRestore::sample_full()],
            look_for: vec![LOOK_STRINGS.to_owned()],
        }
    }

    fn sample_minimal() -> Self {
        Self {
            ready: false,
            next_step: ResumeNextStep::Wait,
            message: "The print is printing, not paused, so there is nothing to resume.".to_owned(),
            paused_s: None,
            stopped_by: None,
            held_by: None,
            reasons: vec![ResumeReason::NotPaused],
            nozzle: NozzleReadiness {
                actual_c: None,
                target_c: None,
                ready: true,
                heater_off: false,
                reheats_itself: false,
            },
            chamber: HeaterReadiness {
                actual_c: None,
                target_c: None,
                ready: true,
            },
            will_restore: Vec::new(),
            look_for: Vec::new(),
        }
    }
}

/// What a resume put back, written once its last item is settled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct ResumeRestoredPayload {
    /// The resume's `print_resumed`.
    pub resumed_event_id: EventId,
    /// Each item put back, in the order it was sent.
    pub items: Vec<RestoredItem>,
    /// The nozzle as the print moved on, against the target it started again
    /// with.
    pub nozzle: HeaterReadiness,
    /// The chamber as the print moved on, against its standing target.
    pub chamber: HeaterReadiness,
    /// When the nozzle was first read ready after the resume, by the rule the
    /// check before a resume uses; absent when it was not read ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nozzle_ready_at: Option<Timestamp>,
    /// When the print counted as moving after the resume; absent when it was
    /// never seen to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_on_at: Option<Timestamp>,
    /// What was put back, what was not seen reaching the printer and what was
    /// not at its target, in one line for a person.
    pub message: String,
}

impl EventPayload for ResumeRestoredPayload {
    const KIND: &'static str = "resume_restored";
}

impl Sample for ResumeRestoredPayload {
    fn sample_full() -> Self {
        Self {
            resumed_event_id: EventId::sample_full(),
            items: vec![RestoredItem::sample_full(), RestoredItem::sample_minimal()],
            nozzle: HeaterReadiness {
                actual_c: Some(240.0),
                target_c: Some(240.0),
                ready: true,
            },
            chamber: HeaterReadiness::sample_full(),
            nozzle_ready_at: Some(Timestamp::sample_full()),
            moved_on_at: Some(Timestamp::sample_full()),
            message: "Put back after the resume: the nozzle at 240 C (the speed rule; PETG at \
                      60% speed prints 10 C cooler than the file's 250 C) and the flow at 95% \
                      (a person's). As the print moved on, neither the nozzle nor the chamber \
                      was off its target."
                .to_owned(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            resumed_event_id: EventId::sample_full(),
            items: Vec::new(),
            nozzle: HeaterReadiness {
                actual_c: None,
                target_c: None,
                ready: true,
            },
            chamber: HeaterReadiness {
                actual_c: None,
                target_c: None,
                ready: true,
            },
            nozzle_ready_at: None,
            moved_on_at: None,
            message: "Nothing was put back after the resume: nothing had been sent through \
                      OctoPrint to put back."
                .to_owned(),
        }
    }
}

/// What a check names to look for on the part after a long stop: strings.
const LOOK_STRINGS: &str = "purge strings or a blob where the nozzle stood over the part, to clear before it prints \
     over them";

/// What a check names to look for on the part after a long stop: the restart.
const LOOK_SEAM: &str = "a line or gap where printing started again";

/// The sentence a check and a record give when this server restarted during
/// the print.
const RESTART_NOTE: &str = "printobserver restarted during this print, so nothing set before \
     the restart was put back: check the speed, the flow, the nozzle, the chamber and the fans \
     at the printer.";

/// The words a heater-off message starts with.
const CLEAR_HEATER: &str = "Clear the heater message on the printer's screen";

/// One send a putting back makes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PutBack {
    /// The chamber's target.
    ChamberTarget(f64),
    /// The chamber's fans.
    ChamberFans(ChamberFanMode),
    /// The flow, in percent.
    Flow(f64),
    /// The speed, in percent.
    Speed(f64),
    /// Tool 0's nozzle target.
    Nozzle(f64),
    /// Input shaping.
    InputShaping(InputShaping),
}

/// One step of a plan: what it sends, the item it is and what it waits for.
#[derive(Debug, Clone, PartialEq)]
struct Step {
    /// What it sends.
    send: PutBack,
    /// The item it is.
    item: PlannedRestore,
    /// What it waits for before it is sent.
    before: Before,
}

/// What one step of a putting back waits for before it is sent.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Before {
    /// Nothing: it is sent in its turn.
    Nothing,
    /// The nozzle target `to_c`, sent by the step before it, reaching the
    /// printer and the nozzle reading within [`NOZZLE_WITHIN_C`] of it: a
    /// speed raised only once the nozzle it needs is hot.
    Heated {
        /// The nozzle target it waits for.
        to_c: f64,
    },
}

/// What a resume puts back, in the order it is sent.
#[derive(Debug, Clone, Default, PartialEq)]
struct Plan {
    /// The steps, in order.
    steps: Vec<Step>,
}

impl Plan {
    /// The nozzle target the plan puts back, when it puts one back.
    fn nozzle_c(&self) -> Option<f64> {
        self.steps.iter().find_map(|step| match step.send {
            PutBack::Nozzle(target_c) => Some(target_c),
            _ => None,
        })
    }

    /// The items, in order.
    fn items(&self) -> Vec<PlannedRestore> {
        self.steps.iter().map(|step| step.item.clone()).collect()
    }
}

/// The source a value's origin is put back as.
const fn source_of(origin: CommandOrigin) -> RestoredSource {
    match origin {
        CommandOrigin::Agent => RestoredSource::Agent,
        CommandOrigin::Operator => RestoredSource::Operator,
        CommandOrigin::File | CommandOrigin::System => RestoredSource::File,
    }
}

/// A temperature as a sentence gives it.
fn degrees(celsius: f64) -> String {
    format!("{celsius:.0} C")
}

/// One item, as a message lists it.
fn item_words(item: &PlannedRestore) -> String {
    let value = match &item.restored {
        Restored::ChamberTarget(value) | Restored::Nozzle(value) => degrees(value.celsius),
        Restored::Flow(value) | Restored::Speed(value) => format!("{:.0}%", value.percent),
        Restored::ChamberFans(RestoredFans::Percent(percent)) => format!("{percent:.0}%"),
        Restored::ChamberFans(RestoredFans::Automatic) => "automatic".to_owned(),
        Restored::InputShaping(value) => shaping_words(&value.input_shaping),
    };
    let what = match item.restored.setting() {
        RestoredSetting::ChamberTarget => "the chamber target at",
        RestoredSetting::ChamberFans => "the chamber fans at",
        RestoredSetting::Flow => "the flow at",
        RestoredSetting::Speed => "the speed at",
        RestoredSetting::Nozzle => "the nozzle at",
        RestoredSetting::InputShaping => "input shaping as",
    };
    let whose = match item.source {
        RestoredSource::File => "the file's",
        RestoredSource::Operator => "a person's",
        RestoredSource::Agent => "the agent's",
        RestoredSource::SpeedRule => "the speed rule's",
    };
    format!("{what} {value} ({whose})")
}

/// Input shaping, as a message gives it.
fn shaping_words(shaping: &InputShaping) -> String {
    let mut words = String::from("the file set it");
    if let Some(axis) = shaping.axis {
        let _ = write!(
            words,
            " for {}",
            match axis {
                ShapedAxis::X => "X",
                ShapedAxis::Y => "Y",
            }
        );
    }
    if let Some(frequency) = shaping.frequency_hz {
        let _ = write!(words, ", {frequency} Hz");
    }
    words
}

/// A list of clauses joined as a sentence joins them.
fn listed(clauses: &[String]) -> String {
    match clauses {
        [] => String::new(),
        [one] => one.clone(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// What was seen of one send, as an outcome.
fn outcome_of(shown: Shown) -> RestoreOutcome {
    match shown {
        Shown::Sent => RestoreOutcome::Sent,
        Shown::Dropped(reason) => RestoreOutcome::Dropped { reason },
        Shown::NotSeen(reason) => RestoreOutcome::NotSeen { reason },
        Shown::Refused(error) => RestoreOutcome::Failed {
            reason: error.to_string(),
        },
    }
}

/// The nozzle target a resumed print starts again with: the lower of the one it
/// `stopped` at and the one `put` back, or whichever is known, or else the one
/// the `printer` holds now.
fn target_after(stopped: Option<f64>, put: Option<f64>, printer: Option<f64>) -> Option<f64> {
    match (stopped, put) {
        (Some(stopped), Some(put)) => Some(stopped.min(put)),
        (stopped, put) => stopped.or(put).or(printer.filter(|target| *target > 0.0)),
    }
}

/// The nozzle's reading and target off one printer read.
fn tool_zero(snapshot: Option<&PrinterSnapshot>) -> (Option<f64>, Option<f64>) {
    let tool = snapshot.and_then(|snapshot| snapshot.tools.first());
    (
        tool.and_then(|tool| tool.actual_c.as_ref())
            .map(printobserver_types::Reported::value),
        tool.and_then(|tool| tool.target_c.as_ref())
            .map(printobserver_types::Reported::value),
    )
}

/// The chamber judged against its target.
fn chamber_readiness(actual_c: Option<f64>, target_c: Option<f64>) -> HeaterReadiness {
    let target_c = target_c.filter(|target| *target > 0.0);
    HeaterReadiness {
        actual_c,
        target_c,
        ready: match (actual_c, target_c) {
            (Some(actual), Some(target)) => actual - target <= CHAMBER_READY_OVER_C,
            _ => true,
        },
    }
}

/// The nozzle judged against the target the print starts again with.
fn nozzle_ready(actual_c: Option<f64>, target_c: Option<f64>) -> bool {
    match (actual_c, target_c) {
        (Some(actual), Some(target)) => actual >= target - NOZZLE_WITHIN_C,
        (None, Some(_)) => false,
        (_, None) => true,
    }
}

/// What one stopped print's check reads of its stop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct StopFacts {
    /// Why the printer stopped.
    pub(crate) cause: PrinterStopCause,
    /// When the stop was recorded.
    pub(crate) since: Timestamp,
    /// What holds it, by the job's state.
    pub(crate) holder: PrinterStopHolder,
    /// The nozzle's target as it stopped.
    pub(crate) nozzle_target_c: Option<f64>,
}

/// What a check reads of the hold a print is in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct HoldFacts {
    /// When it began.
    pub(crate) since: Timestamp,
    /// What made it, when something named it.
    pub(crate) by: Option<StoppedBy>,
}

/// What to do at the printer before a resume from here, for a cold nozzle the
/// printer does not warm itself, in order.
fn warm_first_message(actual_c: Option<f64>, target_c: Option<f64>, heater_off: bool) -> String {
    let reads = actual_c.map_or_else(
        || "gives no reading".to_owned(),
        |actual| format!("reads {}", degrees(actual)),
    );
    let target = target_c.map_or_else(|| "its target".to_owned(), degrees);
    let why = format!(
        "The nozzle {reads}, more than {} below the {target} the print starts again with, and \
         under this pause the printer is not known to warm it by itself before it moves, so \
         printobserver sent nothing and the print stays paused.",
        degrees(NOZZLE_WITHIN_C)
    );
    let steps = format!(
        "look at the printer and check that the nozzle is clear of the part, warm the nozzle to \
         {target} there or in OctoPrint, purge until plastic flows cleanly, then ask to resume \
         again."
    );
    if heater_off {
        format!("{CLEAR_HEATER} and let the nozzle warm up. {why} Then {steps}")
    } else {
        format!("{why} So {steps}")
    }
}

impl Supervisor {
    /// The material a print's start checked, when it checked one.
    async fn restore_material(&self, print_id: PrintId) -> Option<String> {
        self.print_material(print_id).await.ok().flatten()
    }

    /// What a resume of one print puts back now, with the bounded changes
    /// `ending` ended: the steps in the order they are sent.
    async fn restore_plan(
        &self,
        print_id: PrintId,
        ending: &[InterventionId],
        lapsed: &[crate::records::Intervention],
        snapshot: Option<&PrinterSnapshot>,
    ) -> Plan {
        let mut plan = Plan::default();
        // The chamber's target and fans, as restoring the chamber chooses
        // them; the agent's fan speed, still standing, as it was.
        let fan_ending = lapsed
            .iter()
            .any(|held| held.adjustable == Adjustable::ChamberFan && ending.contains(&held.id));
        plan.steps.extend(self.chamber_steps(print_id, fan_ending));
        // The flow last sent, or the value a bounded flow that ran out
        // replaced.
        let flow = self
            .standing_setting(print_id, Setting::Flow, ending)
            .map(|entry| (entry.value, entry.origin))
            .or_else(|| self.replaced(print_id, Setting::Flow, ending, lapsed));
        if let Some((percent, origin)) = flow {
            plan.steps.push(Step {
                send: PutBack::Flow(percent),
                before: Before::Nothing,
                item: PlannedRestore {
                    restored: Restored::Flow(RestoredPercent { percent }),
                    source: source_of(origin),
                    note: None,
                },
            });
        }
        // The speed last sent, with the nozzle that belongs to it; or a
        // nozzle target a person or the agent set, on its own.
        let speed = self
            .standing_setting(print_id, Setting::Speed, ending)
            .map(|entry| (entry.value, entry.origin))
            .or_else(|| self.replaced(print_id, Setting::Speed, ending, lapsed));
        let nozzle = self.standing_setting(print_id, Setting::Nozzle, ending);
        let (_, printer_target) = tool_zero(snapshot);
        if let Some((percent, origin)) = speed {
            let speed_step = Step {
                send: PutBack::Speed(percent),
                before: Before::Nothing,
                item: PlannedRestore {
                    restored: Restored::Speed(RestoredPercent { percent }),
                    source: source_of(origin),
                    note: None,
                },
            };
            let nozzle_step = self
                .nozzle_for_put_back(print_id, percent / 100.0, nozzle, printer_target)
                .await;
            match nozzle_step {
                Some(nozzle_step) => {
                    let heats = match nozzle_step.send {
                        PutBack::Nozzle(to_c) => printer_target.is_none_or(|from| to_c > from),
                        _ => false,
                    };
                    if let (true, PutBack::Nozzle(to_c)) = (heats, nozzle_step.send) {
                        plan.steps.push(nozzle_step);
                        plan.steps.push(Step {
                            before: Before::Heated { to_c },
                            ..speed_step
                        });
                    } else {
                        plan.steps.push(speed_step);
                        plan.steps.push(nozzle_step);
                    }
                }
                None => plan.steps.push(speed_step),
            }
        } else if let Some(entry) = nozzle
            .filter(|entry| matches!(entry.origin, CommandOrigin::Operator | CommandOrigin::Agent))
        {
            plan.steps.push(Step {
                send: PutBack::Nozzle(entry.value),
                before: Before::Nothing,
                item: PlannedRestore {
                    restored: Restored::Nozzle(RestoredCelsius {
                        celsius: entry.value,
                    }),
                    source: source_of(entry.origin),
                    note: None,
                },
            });
        }
        // Input shaping, where the file itself sets it.
        if let Some(index) = self.print_gcode_index(print_id).await
            && let Some(position) = self.job_position(print_id).await
        {
            for shaping in index.input_shaping_at(position) {
                plan.steps.push(Step {
                    send: PutBack::InputShaping(shaping),
                    before: Before::Nothing,
                    item: PlannedRestore {
                        restored: Restored::InputShaping(RestoredShaping {
                            input_shaping: shaping,
                        }),
                        source: RestoredSource::File,
                        note: None,
                    },
                });
            }
        }
        plan
    }

    /// The value a bounded change that is ending replaced, for a setting it
    /// alone stood for: what the change's own record says stood before it,
    /// the print's own.
    fn replaced(
        &self,
        print_id: PrintId,
        setting: Setting,
        ending: &[InterventionId],
        lapsed: &[crate::records::Intervention],
    ) -> Option<(f64, CommandOrigin)> {
        if !self.stood_only_as(print_id, setting, ending) {
            return None;
        }
        lapsed
            .iter()
            .filter(|held| Setting::of(held.adjustable) == Some(setting))
            .filter(|held| ending.contains(&held.id))
            .min_by_key(|held| held.applied_at)
            .and_then(|held| held.prior_value)
            .map(|prior| {
                let value = match setting {
                    Setting::Speed | Setting::Flow => prior * 100.0,
                    Setting::Nozzle => prior,
                };
                (value, CommandOrigin::File)
            })
    }

    /// Where the running job is in its file, when it is this print's.
    async fn job_position(&self, print_id: PrintId) -> Option<i64> {
        let print = self.stores().prints.print(print_id).await.ok()??;
        let job = self.read_job().await.ok()?;
        position_of(&print, &job).and_then(|at| i64::try_from(at).ok())
    }

    /// The nozzle step that belongs to a speed put back, by the speed rule:
    /// a person's own target, still standing, wins; a lower one the agent
    /// set, still standing, is kept; a material with no entry keeps the
    /// target that stood. Never above the file's own target where the print
    /// is unless a person set it higher.
    async fn nozzle_for_put_back(
        &self,
        print_id: PrintId,
        factor: f64,
        standing: Option<crate::standing::Entry>,
        printer_target: Option<f64>,
    ) -> Option<Step> {
        let material = self.restore_material(print_id).await;
        let file = self
            .file_nozzle_now(print_id, true)
            .await
            .map(|set| set.value);
        let figure = material
            .as_deref()
            .zip(file)
            .and_then(|(material, file)| nozzle_for_speed(material, factor, file));
        let percent = format!("{:.0}%", factor * 100.0);
        let step = |value: f64, source: RestoredSource, note: Option<String>| Step {
            send: PutBack::Nozzle(value),
            before: Before::Nothing,
            item: PlannedRestore {
                restored: Restored::Nozzle(RestoredCelsius { celsius: value }),
                source,
                note,
            },
        };
        match (standing, figure) {
            (Some(entry), figure) if entry.origin == CommandOrigin::Operator => {
                let note = figure
                    .filter(|figure| (figure - entry.value).abs() >= 0.5)
                    .map(|figure| {
                        format!(
                            "A person set the nozzle to {}, which does not match {percent} speed: \
                             the speed rule would give {}.",
                            degrees(entry.value),
                            degrees(figure)
                        )
                    });
                Some(step(entry.value, RestoredSource::Operator, note))
            }
            (Some(entry), Some(figure))
                if entry.origin == CommandOrigin::Agent && entry.value <= figure =>
            {
                let note = (entry.value < figure).then(|| {
                    format!(
                        "The agent's lower target of {} is kept; the speed rule would give {} \
                         at {percent} speed.",
                        degrees(entry.value),
                        degrees(figure)
                    )
                });
                Some(step(entry.value, RestoredSource::Agent, note))
            }
            (_, Some(figure)) => {
                let material = material.unwrap_or_default();
                let drop = nozzle_drop_c(&material, factor).unwrap_or_default().round();
                let note = match file {
                    Some(file) if drop > 0.0 => format!(
                        "{material} at {percent} speed prints {} cooler than the file's {}.",
                        degrees(drop),
                        degrees(file)
                    ),
                    Some(file) => format!(
                        "{material} at {percent} speed prints at the file's own {}.",
                        degrees(file)
                    ),
                    None => format!("{material} at {percent} speed."),
                };
                Some(step(figure, RestoredSource::SpeedRule, Some(note)))
            }
            (standing, None) => {
                let (value, source) = match standing {
                    Some(entry) => (entry.value, source_of(entry.origin)),
                    None => (
                        file.or(printer_target.filter(|target| *target > 0.0))?,
                        RestoredSource::File,
                    ),
                };
                let why = material.as_deref().map_or_else(
                    || {
                        "this print's material is not known, because its start was not checked \
                         through printobserver"
                            .to_owned()
                    },
                    |name| format!("printobserver's speed rule has no entry for {name}"),
                );
                let note = format!(
                    "The nozzle keeps the {} target that stood: {why}.",
                    degrees(value)
                );
                Some(step(value, source, Some(note)))
            }
        }
    }

    /// The chamber's steps of a putting back: the target as restoring the
    /// chamber chooses it, and the fans — the agent's speed, still standing
    /// and not `fan_ending`, as it was.
    fn chamber_steps(&self, print_id: PrintId, fan_ending: bool) -> Vec<Step> {
        let Some(put_back) = self.chamber_standing_for_put_back(print_id, fan_ending) else {
            return Vec::new();
        };
        let target = put_back.target.map(|(target_c, origin)| Step {
            send: PutBack::ChamberTarget(target_c),
            before: Before::Nothing,
            item: PlannedRestore {
                restored: Restored::ChamberTarget(RestoredCelsius { celsius: target_c }),
                source: source_of(origin),
                note: None,
            },
        });
        let (mode, origin) = put_back.fans;
        let fans = Step {
            send: PutBack::ChamberFans(mode),
            before: Before::Nothing,
            item: PlannedRestore {
                restored: Restored::ChamberFans(match mode {
                    ChamberFanMode::Automatic => RestoredFans::Automatic,
                    ChamberFanMode::Percent { percent } => RestoredFans::Percent(percent),
                }),
                source: source_of(origin),
                note: None,
            },
        };
        target.into_iter().chain([fans]).collect()
    }

    /// What one print's stop and hold say, for a check.
    async fn hold_and_stop(&self, print_id: PrintId) -> (Option<HoldFacts>, Option<StopFacts>) {
        let job = self.read_job().await.ok();
        (
            self.hold_facts(print_id),
            self.stop_facts(print_id, job.as_ref()),
        )
    }

    /// Whether the active print is ready to resume, and what a resume puts
    /// back once it moves. Changes nothing at the printer.
    ///
    /// # Errors
    ///
    /// The store's own error when the print could not be read.
    pub async fn check_resume(&self, print_id: PrintId) -> Result<ResumeCheck, CoreError> {
        let job = self.read_job().await.ok();
        let snapshot = self.read_snapshot().await.ok();
        self.check_resume_with(print_id, job.as_ref(), snapshot.as_ref())
            .await
    }

    /// [`Self::check_resume`], over one read of the job and the printer.
    #[expect(
        clippy::too_many_lines,
        reason = "one decision over every case the check answers, in the order it ranks them"
    )]
    async fn check_resume_with(
        &self,
        print_id: PrintId,
        job: Option<&JobSnapshot>,
        snapshot: Option<&PrinterSnapshot>,
    ) -> Result<ResumeCheck, CoreError> {
        let now = self.clock().now();
        let lapsed = self.lapsed_of(print_id);
        let ending = self.ending_of(print_id, &lapsed);
        let plan = self
            .restore_plan(print_id, &ending, &lapsed, snapshot)
            .await;
        let (hold, _) = self.hold_and_stop(print_id).await;
        let stop = self.stop_facts(print_id, job);
        let (actual_c, printer_target) = tool_zero(snapshot);
        let stood_still = hold.is_some() || stop.is_some();
        let heater_off = stood_still && printer_target.is_some_and(|target| target <= 0.0);
        let stopped_at = stop
            .and_then(|stop| stop.nozzle_target_c)
            .or_else(|| self.stopped_target(print_id))
            .filter(|target| *target > 0.0);
        let nozzle_target = target_after(stopped_at, plan.nozzle_c(), printer_target);
        let at_screen = stop.is_some_and(|stop| stop.holder == PrinterStopHolder::PrinterScreen);
        let firmware_holds = self.firmware_pause_answered(print_id)
            && self
                .read_pause_scripts()
                .await
                .is_ok_and(|scripts| scripts.resume_sends_firmware_resume);
        let reheats_itself = at_screen || firmware_holds;
        let nozzle = NozzleReadiness {
            actual_c,
            target_c: nozzle_target,
            ready: nozzle_ready(actual_c, nozzle_target),
            heater_off,
            reheats_itself,
        };
        let (facts, _, _) = self.chamber_facts(print_id);
        let chamber = chamber_readiness(
            facts.as_ref().and_then(|facts| facts.actual_c),
            facts.as_ref().and_then(|facts| facts.target_c),
        );
        let since = stop.map(|stop| stop.since).or(hold.map(|hold| hold.since));
        let paused_s = since.map(|since| seconds_between(since, now).max(0));
        let stopped_by = if stop.is_some() {
            Some(StoppedBy::Printer)
        } else {
            hold.map(|hold| hold.by.unwrap_or(StoppedBy::Outside))
        };
        let transition = job.and_then(|job| job.pause_transition);
        let paused = job.is_some_and(|job| job.state == PrinterState::Paused);
        let held_by = if at_screen {
            Some(ResumeHolder::PrinterScreen)
        } else if firmware_holds && (paused || stood_still) {
            Some(ResumeHolder::Firmware)
        } else if paused || transition.is_some() || stop.is_some() {
            Some(ResumeHolder::Octoprint)
        } else {
            None
        };
        let mut reasons = Vec::new();
        if heater_off {
            reasons.push(ResumeReason::NozzleHeaterOff);
        }
        if !nozzle.ready
            && let Some(target_c) = nozzle_target
        {
            reasons.push(ResumeReason::NozzleCold { actual_c, target_c });
        }
        if let (false, Some(actual_c), Some(target_c)) =
            (chamber.ready, chamber.actual_c, chamber.target_c)
        {
            reasons.push(ResumeReason::ChamberHot { actual_c, target_c });
        }
        let restarted = self.restarted_during(print_id);
        if restarted {
            reasons.push(ResumeReason::SettingsBeforeRestartUnknown);
        }
        let paused_long = paused_s
            .is_some_and(|waited| u64::try_from(waited).unwrap_or_default() >= LONG_STOP.as_secs());
        let look_for = if paused_long {
            vec![LOOK_STRINGS.to_owned(), LOOK_SEAM.to_owned()]
        } else {
            Vec::new()
        };
        let (next_step, mut message) = if at_screen {
            reasons.insert(0, ResumeReason::HeldAtPrinterScreen);
            (
                ResumeNextStep::ContinueAtPrinter,
                self.continue_words(stop, heater_off),
            )
        } else if let Some(state) = transition {
            reasons.insert(0, ResumeReason::PauseStateChanging { state });
            let wait = match state {
                PauseTransition::Pausing => {
                    "OctoPrint is still pausing the print: wait until it says Paused, then ask \
                     again."
                }
                PauseTransition::Resuming => {
                    "OctoPrint is already resuming the print, so it is carrying on: there is \
                     nothing to resume."
                }
            };
            (ResumeNextStep::Wait, heater_first(heater_off, wait))
        } else if !stood_still && !paused {
            reasons.insert(0, ResumeReason::NotPaused);
            (
                ResumeNextStep::Wait,
                "The print is printing, not paused, so there is nothing to resume.".to_owned(),
            )
        } else if !nozzle.ready && reheats_itself {
            let target = nozzle_target.map_or_else(|| "its target".to_owned(), degrees);
            let reads = actual_c.map_or_else(String::new, |actual| {
                format!("The nozzle reads {}. ", degrees(actual))
            });
            let warms = format!(
                "printer warms its nozzle back to {target} by itself once the resume is sent, \
                 before it moves."
            );
            (
                ResumeNextStep::Resume,
                if heater_off {
                    format!("{CLEAR_HEATER}; {reads}the {warms}")
                } else {
                    format!("{reads}The {warms}")
                },
            )
        } else if !nozzle.ready {
            (
                ResumeNextStep::WarmNozzleFirst,
                warm_first_message(actual_c, nozzle_target, heater_off),
            )
        } else {
            let reads = match (actual_c, nozzle_target) {
                (Some(actual), Some(target)) => format!(
                    "the nozzle reads {} against the {} the print starts again with",
                    degrees(actual),
                    degrees(target)
                ),
                _ => "nothing holds it back".to_owned(),
            };
            (
                ResumeNextStep::Resume,
                heater_first(
                    heater_off,
                    &format!("The print is ready to resume: {reads}."),
                ),
            )
        };
        let ready = next_step == ResumeNextStep::Resume;
        if let (Some(actual), Some(target)) = (chamber.actual_c, chamber.target_c)
            && !chamber.ready
        {
            let _ = write!(
                message,
                " The chamber reads {}, more than {} over its {} target; that does not hold \
                 the resume back.",
                degrees(actual),
                degrees(CHAMBER_READY_OVER_C),
                degrees(target)
            );
        }
        let items = plan.items();
        if !items.is_empty() {
            let listed_items: Vec<String> = items.iter().map(item_words).collect();
            let _ = write!(
                message,
                " Once the print moves, printobserver puts back {}.",
                listed(&listed_items)
            );
            for note in items.iter().filter_map(|item| item.note.as_deref()) {
                let _ = write!(message, " {note}");
            }
        }
        if restarted {
            let _ = write!(message, " {RESTART_NOTE}");
        }
        Ok(ResumeCheck {
            ready,
            next_step,
            message,
            paused_s,
            stopped_by,
            held_by,
            reasons,
            nozzle,
            chamber,
            will_restore: items,
            look_for,
        })
    }

    /// What a check says to do at the printer's screen, which holds the print.
    fn continue_words(&self, stop: Option<StopFacts>, heater_off: bool) -> String {
        let purge = match stop.map(|stop| stop.cause) {
            Some(PrinterStopCause::FilamentRequest) => {
                "load the filament it asks for, purge until plastic flows cleanly, clear the \
                 strings off the part, then press Continue"
            }
            Some(PrinterStopCause::PrinterRequest) => {
                "do what its screen asks, purge until plastic flows cleanly, clear the strings \
                 off the part, then press Continue"
            }
            Some(PrinterStopCause::ExtruderStall) | None => {
                "purge until plastic flows cleanly, clear the strings off the part, then press \
                 Continue"
            }
        };
        let _ = self;
        let steps = if heater_off {
            format!("{CLEAR_HEATER} and let the nozzle warm up, then {purge}.")
        } else {
            let mut letters = purge.chars();
            letters.next().map_or_else(String::new, |first| {
                format!("{}{}.", first.to_uppercase(), letters.as_str())
            })
        };
        format!(
            "{steps} The printer holds the print at its own screen, so a resume sent from here \
             would only queue behind it; on Continue it heats its nozzle back up by itself \
             before it moves."
        )
    }

    /// The bounded changes that ran out while a print stood still and that its
    /// putting back ends itself: those of a setting it puts back whose value
    /// stands here.
    fn ending_of(
        &self,
        print_id: PrintId,
        lapsed: &[crate::records::Intervention],
    ) -> Vec<InterventionId> {
        let restarted = self.restarted_during(print_id);
        lapsed
            .iter()
            .filter(|held| match held.adjustable {
                Adjustable::ChamberFan => !restarted,
                adjustable => Setting::of(adjustable)
                    .is_some_and(|setting| self.stands_as(print_id, setting, held.id)),
            })
            .map(|held| held.id)
            .collect()
    }

    /// The resume's check before it is sent: the decision taken, or — for an
    /// operator's resume of a print whose nozzle is cold under a pause the
    /// firmware does not hold — its refusal; and the check it was decided
    /// on, which the resume's answer carries.
    pub(crate) async fn check_before_resume(
        &self,
        print_id: PrintId,
    ) -> Result<(Option<RejectionReason>, ResumeCheck), CoreError> {
        // Boxed: the check reads the printer, the plan and the stop, and every
        // request that resumes a print awaits it.
        let check = Box::pin(self.check_resume(print_id)).await?;
        let refusal = (check.next_step == ResumeNextStep::WarmNozzleFirst).then(|| {
            RejectionReason::NozzleNotReady {
                nozzle_c: check.nozzle.actual_c,
                target_c: check.nozzle.target_c,
                message: check.message.clone(),
            }
        });
        Ok((refusal, check))
    }

    /// Note one read of a print's job against the putting back it is owed:
    /// the nozzle target its stop began with, the nozzle once it is ready, and
    /// — once the print counts as moving, with no printer stop open — that the
    /// putting back may run.
    pub(crate) async fn follow_put_back(
        &self,
        print: &crate::records::PrintRecord,
        job: &JobSnapshot,
    ) {
        let held = self.hold_facts(print.id).is_some() || self.printer_stop_open(print.id);
        if held && self.stopped_target(print.id).is_none() {
            let snapshot = self.read_snapshot().await.ok();
            if let (_, Some(target)) = tool_zero(snapshot.as_ref()) {
                self.note_stopped_target(print.id, target);
            }
        }
        let Some(owed) = self.owed_put_back(print.id) else {
            return;
        };
        if owed.nozzle_ready_at.is_none() {
            self.follow_nozzle_ready(print.id).await;
        }
        let printing = job.state == PrinterState::Printing && job.pause_transition.is_none();
        if printing
            && !self.printer_stop_open(print.id)
            && let Some(moved_on_at) = self.resume_moved(print, job)
        {
            self.may_put_back(print.id, moved_on_at);
        }
    }

    /// Read a resumed print's nozzle, and note when it is first ready by the
    /// rule the check before a resume uses.
    async fn follow_nozzle_ready(&self, print_id: PrintId) {
        let Ok(snapshot) = self.read_snapshot().await else {
            return;
        };
        let at = self.clock().now();
        let (actual_c, printer_target) = tool_zero(Some(&snapshot));
        if actual_c.is_none() {
            return;
        }
        let lapsed = self.lapsed_of(print_id);
        let ending = self.ending_of(print_id, &lapsed);
        let plan = self
            .restore_plan(print_id, &ending, &lapsed, Some(&snapshot))
            .await;
        let target = target_after(
            self.stopped_target(print_id),
            plan.nozzle_c(),
            printer_target,
        );
        if nozzle_ready(actual_c, target) {
            self.note_nozzle_ready(print_id, at);
        }
    }

    /// Run every putting back that may run now. One that could not read its
    /// print is run again on the next round; one that ran and could not be
    /// written down has only its record written on the next round, so no
    /// setting is sent twice.
    pub async fn run_put_backs(&self) {
        for (print_id, payload) in self.take_unwritten() {
            self.write_restored(print_id, payload).await;
        }
        for (print_id, owed, moved_on_at) in self.begin_ready_put_backs() {
            if self.put_back(print_id, owed, moved_on_at).await.is_err() {
                self.owe_again(print_id, owed.resumed_event_id);
            }
        }
    }

    /// Put back what one print's resume owes it, and write it down.
    #[expect(
        clippy::too_many_lines,
        reason = "one putting back: what stands, sent in order, settled and written down"
    )]
    async fn put_back(
        &self,
        print_id: PrintId,
        owed: Owed,
        moved_on_at: Timestamp,
    ) -> Result<(), CoreError> {
        // What the operator keeps does not change while this chooses what
        // stands and sends it. It is let go of for each wait on the printer,
        // or a hold and the agent's next change would wait out the heating:
        // all that is unsent by then already stands as it will be sent.
        let mut holding = Some(self.holding().acquire(print_id).await);
        self.holds_of(print_id).await?;
        let print = self.stores().prints.print(print_id).await?;
        if print.is_none_or(|print| print.ended_at.is_some()) {
            self.forget_standing(print_id);
            return Ok(());
        }
        let snapshot = self.read_snapshot().await.ok();
        // The nozzle as the print moved on.
        let (actual_c, printer_target) = tool_zero(snapshot.as_ref());
        let lapsed = self.lapsed_of(print_id);
        let ending = self.ending_of(print_id, &lapsed);
        let plan = self
            .restore_plan(print_id, &ending, &lapsed, snapshot.as_ref())
            .await;
        let moved_target = target_after(
            self.stopped_target(print_id),
            plan.nozzle_c(),
            printer_target,
        );
        let nozzle_at_move = HeaterReadiness {
            actual_c,
            target_c: moved_target,
            ready: nozzle_ready(actual_c, moved_target),
        };
        if actual_c.is_some() && nozzle_at_move.ready {
            self.note_nozzle_ready(print_id, self.clock().now());
        }
        let (facts, _, _) = self.chamber_facts(print_id);
        let chamber_target_c = facts.as_ref().and_then(|facts| facts.target_c);
        // What ran out while the print stood still ends now: what it
        // replaced stands again.
        let replaced: Vec<(Setting, f64)> = [Setting::Speed, Setting::Flow]
            .into_iter()
            .filter_map(|setting| {
                self.replaced(print_id, setting, &ending, &lapsed)
                    .map(|(value, _)| (setting, value))
            })
            .collect();
        self.end_standing(print_id, &ending);
        for (setting, value) in replaced {
            self.stand_setting(print_id, setting, value, CommandOrigin::File);
        }
        let mut items: Vec<RestoredItem> = Vec::new();
        let mut nozzle_failed: Option<String> = None;
        for step in &plan.steps {
            let outcome = match step.send {
                _ if let (Before::Heated { .. }, Some(failed)) = (step.before, &nozzle_failed) => {
                    RestoreOutcome::Failed {
                        reason: format!("{failed}, so the speed was not raised"),
                    }
                }
                _ if let Before::Heated { to_c } = step.before => {
                    drop(holding.take());
                    let (heated, read_c) = self.nozzle_heated(to_c).await;
                    holding = Some(self.holding().acquire(print_id).await);
                    if heated {
                        self.send_put_back(print_id, step.send).await
                    } else {
                        RestoreOutcome::Failed {
                            reason: heat_wait_words(to_c, read_c),
                        }
                    }
                }
                send => {
                    let outcome = self.send_put_back(print_id, send).await;
                    // A target not seen going out may have: the speed still
                    // waits for the nozzle to read hot.
                    if let (
                        PutBack::Nozzle(to_c),
                        RestoreOutcome::Dropped { reason } | RestoreOutcome::Failed { reason },
                    ) = (send, &outcome)
                    {
                        nozzle_failed = Some(format!(
                            "the nozzle target of {} did not reach the printer ({reason})",
                            degrees(to_c)
                        ));
                    }
                    outcome
                }
            };
            items.push(RestoredItem {
                restored: step.item.restored,
                source: step.item.source,
                outcome,
                note: step.item.note.clone(),
            });
        }
        drop(holding);
        // The chamber as the print moved on: its first reading since.
        let chamber_at_move =
            chamber_readiness(self.chamber_after_resume().await, chamber_target_c);
        let nozzle_ready_at = match self.owed_put_back(print_id) {
            Some(now) if now.resumed_event_id == owed.resumed_event_id => now.nozzle_ready_at,
            _ => owed.nozzle_ready_at,
        };
        // The bounded changes it ended are settled by what became of their
        // settings; the rest are ended as any expiry ends them, now the print
        // has moved. One that runs out meanwhile is ended by the next round.
        loop {
            let taken = self.end_put_back(
                print_id,
                owed.resumed_event_id,
                &ending,
                self.stopped_or_waiting(print_id),
            );
            if taken.is_empty() {
                break;
            }
            for intervention in taken {
                if ending.contains(&intervention.id) {
                    let outcome = settled_by(&items, intervention.adjustable);
                    let _ = self.settle_expired(&intervention, outcome).await;
                } else {
                    let _ = self.expire_intervention(&intervention).await;
                }
            }
        }
        let message = restored_message(
            print_id,
            &items,
            &nozzle_at_move,
            &chamber_at_move,
            self.restarted_during(print_id),
        );
        let payload = ResumeRestoredPayload {
            resumed_event_id: owed.resumed_event_id,
            items,
            nozzle: nozzle_at_move,
            chamber: chamber_at_move,
            nozzle_ready_at,
            moved_on_at: Some(moved_on_at),
            message,
        };
        if !self.stopped_or_waiting(print_id) {
            self.forget_stopped_target(print_id);
        }
        self.write_restored(print_id, payload).await;
        Ok(())
    }

    /// Write down what one putting back did, or keep it for the next round.
    async fn write_restored(&self, print_id: PrintId, payload: ResumeRestoredPayload) {
        let written = match EventBody::of(&payload) {
            Ok(body) => self.append_system_event(print_id, body).await.map(drop),
            Err(error) => Err(error.into()),
        };
        if written.is_err() {
            self.keep_unwritten(print_id, payload);
        }
    }

    /// Send one item a putting back makes, through the one chokepoint, and
    /// answer what became of it.
    async fn send_put_back(&self, print_id: PrintId, send: PutBack) -> RestoreOutcome {
        let shown = match self
            .issue_decided_action(Decided::PutBack { print_id, send })
            .await
        {
            Ok(IssuedAs::PutBack(shown)) => shown,
            Ok(_) => Shown::Refused(PrinterError::Malformed {
                detail: "the putting back was answered as another request".to_owned(),
            }),
            Err(error) => Shown::Refused(PrinterError::Malformed {
                detail: error.to_string(),
            }),
        };
        outcome_of(shown)
    }
}

/// How a bounded change a putting back ended is settled: by what became of the
/// setting put back for it.
fn settled_by(items: &[RestoredItem], adjustable: Adjustable) -> InterventionOutcome {
    let setting = match adjustable {
        Adjustable::ChamberFan => Some(RestoredSetting::ChamberFans),
        Adjustable::Feedrate => Some(RestoredSetting::Speed),
        Adjustable::Flowrate => Some(RestoredSetting::Flow),
        Adjustable::ToolTarget { tool: 0 } => Some(RestoredSetting::Nozzle),
        _ => None,
    };
    items
        .iter()
        .find(|item| Some(item.restored.setting()) == setting)
        .map_or(InterventionOutcome::RestoreUnavailable, |item| {
            item.outcome
                .reason()
                .map_or(InterventionOutcome::Restored, |reason| {
                    InterventionOutcome::RestoreFailed {
                        reason: reason.to_owned(),
                    }
                })
        })
}

/// A message that starts with clearing the heater message, when the heater is
/// off.
fn heater_first(heater_off: bool, rest: &str) -> String {
    if heater_off {
        format!("{CLEAR_HEATER} and let the nozzle warm up. {rest}")
    } else {
        rest.to_owned()
    }
}

/// Why a speed rise that waited for its nozzle was not sent.
fn heat_wait_words(to_c: f64, read_c: Option<f64>) -> String {
    let read = read_c.map_or_else(
        || "the nozzle gave no reading".to_owned(),
        |read| format!("the nozzle read {}", degrees(read)),
    );
    format!(
        "{read}, short of {} within the {} s wait for it to heat to {}, so the speed was not \
         raised",
        degrees(to_c - NOZZLE_WITHIN_C),
        crate::nozzle_follow::NOZZLE_HEAT_WAIT.as_secs(),
        degrees(to_c)
    )
}

/// A heater as the print moved on, for a message.
fn at_move_words(what: &str, readiness: &HeaterReadiness) -> Option<String> {
    match (readiness.actual_c, readiness.target_c) {
        (Some(actual), Some(target)) if !readiness.ready => Some(format!(
            "the {what} read {} against its {} target",
            degrees(actual),
            degrees(target)
        )),
        _ => None,
    }
}

/// The one line a putting back is recorded with.
fn restored_message(
    print_id: PrintId,
    items: &[RestoredItem],
    nozzle: &HeaterReadiness,
    chamber: &HeaterReadiness,
    restarted: bool,
) -> String {
    let as_planned = |item: &RestoredItem| PlannedRestore {
        restored: item.restored,
        source: item.source,
        note: item.note.clone(),
    };
    let sent: Vec<String> = items
        .iter()
        .filter(|item| item.outcome == RestoreOutcome::Sent)
        .map(|item| item_words(&as_planned(item)))
        .collect();
    let mut message = if sent.is_empty() {
        if items.is_empty() {
            "Nothing was put back after the resume: nothing had been sent through OctoPrint to \
             put back."
                .to_owned()
        } else {
            "Nothing put back after the resume was seen going out to the printer.".to_owned()
        }
    } else {
        format!("Put back after the resume: {}.", listed(&sent))
    };
    for item in items {
        if let Some(note) = &item.note {
            let _ = write!(message, " {note}");
        }
    }
    for item in items {
        let Some(reason) = item.outcome.reason() else {
            continue;
        };
        let what = match item.outcome {
            RestoreOutcome::Dropped { .. } => "was dropped and did not reach the printer",
            RestoreOutcome::NotSeen { .. } => {
                "was given to OctoPrint but not seen going out, so check it at the printer"
            }
            RestoreOutcome::Failed { .. } | RestoreOutcome::Sent => {
                "failed and did not reach the printer"
            }
        };
        let _ = write!(
            message,
            " {} {what}: {}.",
            capitalised(&item_words(&as_planned(item))),
            reason.trim_end_matches('.')
        );
        // The setting to turn on is named only where OctoPrint's own words
        // said it was why.
        if item.restored.setting() == RestoredSetting::ChamberTarget {
            let _ = write!(
                message,
                " {}",
                crate::chamber::resend_steps(print_id, Some(reason))
            );
        }
    }
    let seen_sent = |setting: RestoredSetting| {
        items
            .iter()
            .find(|item| item.restored.setting() == setting)
            .map(|item| item.outcome == RestoreOutcome::Sent)
    };
    if let (Some(speed), Some(nozzle_sent)) = (
        seen_sent(RestoredSetting::Speed),
        seen_sent(RestoredSetting::Nozzle),
    ) && speed != nozzle_sent
    {
        message.push_str(" So the speed and the nozzle may not match.");
    }
    let off: Vec<String> = [
        at_move_words("nozzle", nozzle),
        at_move_words("chamber", chamber),
    ]
    .into_iter()
    .flatten()
    .collect();
    if off.is_empty() {
        let chamber_known = chamber.target_c.is_none() || chamber.actual_c.is_some();
        if chamber_known {
            message.push_str(
                " As the print moved on, neither the nozzle nor the chamber was off its target.",
            );
        } else {
            message.push_str(
                " As the print moved on, the nozzle was not off its target, and the chamber was \
                 not known: it gave no reading.",
            );
        }
    } else {
        let _ = write!(message, " As the print moved on, {}.", listed(&off));
        if chamber.target_c.is_some() && chamber.actual_c.is_none() {
            message.push_str(" The chamber was not known: it gave no reading.");
        }
    }
    if restarted {
        let _ = write!(message, " {RESTART_NOTE}");
    }
    message
}

/// A clause with its first letter upper-cased.
fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}
