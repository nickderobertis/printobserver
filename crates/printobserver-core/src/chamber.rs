//! The chamber and the heatbreak: what they read, what the chamber was really
//! asked for, and the warnings when either runs hot.
//!
//! # Readings
//!
//! A printer with an enclosed chamber reports the chamber's temperature and
//! its heatbreak's in its own temperature reports, which the printer port
//! reads off the push channel ([`TerminalFact::Temperatures`]). Each reading is
//! kept with when it arrived, on the clock supervision is driven by, and is
//! read only for [`READING_FRESH_FOR`]: an older one is absent rather than
//! stale. Every read of the printer's snapshot carries them
//! ([`Supervisor::read_snapshot`]) — the status read, the recorded
//! observation and a turn's facts alike — and a printer that reports neither
//! reads exactly as it did.
//!
//! # What was really sent
//!
//! `OctoPrint` drops every `M141` and `M191` while its printer profile says
//! the printer has no heated chamber, and with no target the printer's own
//! chamber fans stay off. So the chamber commands the host sent or dropped
//! ([`TerminalFact::Chamber`]) are read too, and each print keeps its
//! standing chamber target and fan mode, each with whether it was really sent
//! and whose it was ([`CommandOrigin`]): the file's own when the print's file
//! holds that command and an earlier one of the same has not already been
//! read as it, printobserver's — the agent's, the system's or an operator's
//! through printobserver — when this supervisor sent it, and an operator's for
//! any other command that went through `OctoPrint`. While the print's file has
//! not been indexed, a command read while a print runs is read as the file's.
//! A value set on the printer's own screen is not visible here and is never
//! guessed: the fans read [`ChamberFanMode::Automatic`] until a command says
//! otherwise, which is how the firmware starts them.
//!
//! # Warnings
//!
//! A [`ChamberHeatWarningPayload`] is written once per cause until that cause
//! clears, and each gives the print's agent a turn at once:
//!
//! * [`ChamberHeatCause::TargetNotSent`] — the file or an actor asked for a
//!   chamber target and the host dropped it, written as the drop is read;
//! * [`ChamberHeatCause::ChamberHot`] — the chamber read
//!   [`CHAMBER_HOT_OVER_C`] or more over the standing target for
//!   [`HOT_FOR`], a target the host dropped included;
//! * [`ChamberHeatCause::HeatbreakHot`] — the heatbreak read
//!   [`HEATBREAK_HOT_OVER_C`] or more over its own target for [`HOT_FOR`].
//!
//! A [`ChamberHeatClearedPayload`] names the cause that ended. Every message
//! telling a person to send the target again gives the whole command to do it
//! with, this print's id and a reason in it.
//!
//! # Acting on it
//!
//! [`PrintAction::RestoreChamber`](crate::records::PrintAction) sends the
//! standing target and fan mode again, and
//! [`PrintAction::SetChamberFan`](crate::records::PrintAction) holds the fans
//! at a percentage. Both go through the one chokepoint every action takes, and
//! a command the host's endpoint took is done only once its terminal shows it
//! going out ([`SENT_WAIT`]): one it dropped is recorded as failed with the
//! host's own reason, and changes nothing standing. While the push channel is
//! down there is no terminal to read, and the host's own answer decides.

use core::fmt::Write as _;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{MutexGuard, PoisonError};
use std::time::Duration;

use printobserver_printer_api::{
    Adjustable, ChamberCommand, ChamberFanMode, CommandSent, HEATER_ACTUAL_C_RANGE,
    HEATER_TARGET_C_RANGE, HeaterReading, HeaterSnapshot, PrinterError, PrinterSnapshot,
    TemperatureReport,
};
use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::{EventBody, EventPayload, PrintId, Reported};

use crate::error::CoreError;
use crate::records::ActorClass;
use crate::standing::Shown;
use crate::supervisor::Supervisor;

/// How long a temperature reading is read for: an older one is absent rather
/// than stale.
pub const READING_FRESH_FOR: Duration = Duration::from_secs(60);

/// How far over its standing target the chamber reads before it counts as
/// hot, in degrees Celsius.
pub const CHAMBER_HOT_OVER_C: f64 = 4.0;

/// How far over its own target the heatbreak reads before it counts as hot,
/// in degrees Celsius.
pub const HEATBREAK_HOT_OVER_C: f64 = 8.0;

/// How long the chamber or the heatbreak reads hot before it is warned about.
pub const HOT_FOR: Duration = Duration::from_secs(5 * 60);

/// How long a chamber command the host's endpoint took is waited on to show
/// on its terminal, going out or dropped, before it is read as never sent,
/// when nothing configures it ([`CoreConfig::chamber_sent_wait`](crate::CoreConfig)).
///
/// A wait for something a real socket delivers, so it is measured on the
/// host's own clock rather than the one supervision is driven by.
pub const SENT_WAIT: Duration = Duration::from_secs(5);

/// How many times the wait for a command to go out a chamber reading is
/// waited for once a resumed print has carried on: a printer reports its
/// temperatures every few seconds.
const CHAMBER_READ_WAITS: u32 = 3;

/// What a chamber command the host accepted is left at while its push channel
/// is down, so that no terminal can show it going out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unread {
    /// The host's own answer decides: a chamber action's.
    HostDecides,
    /// Only the terminal counts, and a command it never shows going out is
    /// not sent: a resume's putting back, whose record says so.
    TerminalOnly,
}

/// The reason the command a person is handed to send the chamber's target
/// again carries, word for word.
pub const RESEND_REASON: &str = "OctoPrint dropped the chamber target";

/// Why the chamber or the heatbreak is warned about.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ChamberHeatCause {
    /// The file or an actor asked for a chamber target and the host dropped
    /// it: the printer never received it, and its chamber fans are not
    /// driven towards it.
    TargetNotSent,
    /// The chamber has read 4 °C or more over its standing target for five
    /// minutes.
    ChamberHot,
    /// The heatbreak has read 8 °C or more over its own target for five
    /// minutes.
    HeatbreakHot,
}

impl Sample for ChamberHeatCause {
    fn sample_full() -> Self {
        Self::TargetNotSent
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::ChamberHot, Self::HeatbreakHot]
    }
}

/// Whose a chamber command was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandOrigin {
    /// The print's own file.
    File,
    /// The supervising agent, through printobserver.
    Agent,
    /// printobserver itself.
    System,
    /// A person: through printobserver, or any other command that went
    /// through `OctoPrint`.
    Operator,
}

impl CommandOrigin {
    /// The origin of a command printobserver sent for one actor class.
    pub(crate) const fn of(class: ActorClass) -> Self {
        match class {
            ActorClass::Agent => Self::Agent,
            ActorClass::System => Self::System,
            ActorClass::Operator => Self::Operator,
        }
    }
}

/// The chamber as a print's supervision holds it: what it reads, the target
/// standing for it, whether the printer received that target, and how its
/// fans run.
///
/// Every field is always written: a reading absent from the last minute is
/// `null`, as is a target nobody set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(
    crate = "printobserver_types::schemars",
    transform = crate::gcode_index::null_is_sent
)]
pub struct ChamberFacts {
    /// The temperature it reads, in degrees Celsius; `null` when it has not
    /// reported one in the last minute.
    pub actual_c: Option<f64>,
    /// The standing target, in degrees Celsius, whether or not the printer
    /// received it; `null` when nobody set one.
    pub target_c: Option<f64>,
    /// Whether the printer received the standing target. Both values are
    /// real: a target the host dropped was never sent to the printer.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    #[schemars(extend("x-two-valued-fact" = true))]
    pub target_sent: bool,
    /// How its fans run, as the last command the printer received says.
    pub fan: ChamberFanMode,
}

impl Sample for ChamberFacts {
    fn sample_full() -> Self {
        Self {
            actual_c: Some(41.5),
            target_c: Some(35.0),
            target_sent: false,
            fan: ChamberFanMode::Automatic,
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            actual_c: None,
            target_c: None,
            target_sent: true,
            fan: ChamberFanMode::Percent { percent: 40.0 },
        }]
    }
}

/// The heatbreak as a print's supervision holds it: what it reads and its
/// target, each in degrees Celsius. Both fields are always written: a reading
/// absent from the last minute is `null`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(
    crate = "printobserver_types::schemars",
    transform = crate::gcode_index::null_is_sent
)]
pub struct HeatbreakFacts {
    /// The temperature it reads; `null` when it has not reported one in the
    /// last minute.
    pub actual_c: Option<f64>,
    /// Its target, as it last reported it.
    pub target_c: Option<f64>,
}

impl Sample for HeatbreakFacts {
    fn sample_full() -> Self {
        Self {
            actual_c: Some(50.2),
            target_c: Some(36.0),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            actual_c: None,
            target_c: Some(36.0),
        }]
    }
}

/// The chamber or the heatbreak needs a person's attention: written once per
/// cause until it clears, and each gives the print's agent a turn at once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct ChamberHeatWarningPayload {
    /// Why.
    pub cause: ChamberHeatCause,
    /// The chamber's temperature as it was warned about, in degrees Celsius;
    /// absent when it read none in the last minute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chamber_actual_c: Option<f64>,
    /// The heatbreak's temperature, likewise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heatbreak_actual_c: Option<f64>,
    /// The heatbreak's own target, as it last reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heatbreak_target_c: Option<f64>,
    /// The chamber's standing target, in degrees Celsius; absent when nobody
    /// set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_c: Option<f64>,
    /// Whether the printer received that target. Both values are real: a
    /// target the host dropped was never sent.
    // llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
    #[schemars(extend("x-two-valued-fact" = true))]
    pub target_sent: bool,
    /// What is wrong and how to put it right, for a person, in plain
    /// sentences.
    pub message: String,
}

impl EventPayload for ChamberHeatWarningPayload {
    const KIND: &'static str = "chamber_heat_warning";
}

impl Sample for ChamberHeatWarningPayload {
    fn sample_full() -> Self {
        Self {
            cause: ChamberHeatCause::ChamberHot,
            chamber_actual_c: Some(41.5),
            heatbreak_actual_c: Some(50.2),
            heatbreak_target_c: Some(36.0),
            target_c: Some(35.0),
            target_sent: false,
            message: hot_message(
                ChamberHeatCause::ChamberHot,
                PrintId::sample_full(),
                &Measured {
                    actual_c: Some(41.5),
                    target_c: Some(35.0),
                    target_sent: false,
                    why: None,
                },
            ),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            cause: ChamberHeatCause::TargetNotSent,
            chamber_actual_c: None,
            heatbreak_actual_c: None,
            heatbreak_target_c: None,
            target_c: None,
            target_sent: false,
            message: "The printer never received the chamber target.".to_owned(),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            cause: ChamberHeatCause::HeatbreakHot,
            ..Self::sample_full()
        }]
    }
}

/// A cause a [`ChamberHeatWarningPayload`] named has ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct ChamberHeatClearedPayload {
    /// The cause that ended.
    pub cause: ChamberHeatCause,
    /// That it ended, in one plain sentence.
    pub message: String,
}

impl EventPayload for ChamberHeatClearedPayload {
    const KIND: &'static str = "chamber_heat_cleared";
}

impl Sample for ChamberHeatClearedPayload {
    fn sample_full() -> Self {
        Self {
            cause: ChamberHeatCause::ChamberHot,
            message: cleared_message(ChamberHeatCause::ChamberHot),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![
            Self {
                cause: ChamberHeatCause::TargetNotSent,
                message: cleared_message(ChamberHeatCause::TargetNotSent),
            },
            Self {
                cause: ChamberHeatCause::HeatbreakHot,
                message: cleared_message(ChamberHeatCause::HeatbreakHot),
            },
        ]
    }
}

/// One value, with when it arrived on [`Clock::elapsed`](crate::Clock::elapsed).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Timed<T> {
    /// When.
    at: Duration,
    /// What.
    value: T,
}

/// One standing chamber setting: its value, whether it was really sent, and
/// whose it was.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Standing<T> {
    /// The value.
    value: T,
    /// Whether the host sent it to the printer.
    sent: bool,
    /// Whose it was.
    origin: CommandOrigin,
}

/// What one print's supervision holds of its chamber.
#[derive(Debug, Clone, Default, PartialEq)]
struct PrintChamber {
    /// The standing target: the last anybody asked for.
    target: Option<Standing<f64>>,
    /// The file's own last target.
    file_target: Option<f64>,
    /// A person's own target, set after the file's last.
    person_target: Option<f64>,
    /// The standing fan mode: the last one the printer received.
    fan: Option<Standing<ChamberFanMode>>,
    /// A person's own fan mode, set after the file's last.
    person_fan: Option<ChamberFanMode>,
    /// How many of each of the file's own commands have been read as the
    /// file's.
    file_read: BTreeMap<String, usize>,
    /// The causes warned about and not yet cleared.
    warned: BTreeSet<ChamberHeatCause>,
    /// Since when each hot cause has read hot, on the supervision clock.
    hot_since: BTreeMap<ChamberHeatCause, Duration>,
    /// Why the standing target was dropped, as the host said it.
    dropped_why: Option<String>,
}

/// A chamber command printobserver sent, waiting for the host's terminal to
/// say what became of it.
#[derive(Debug, Clone, PartialEq)]
struct Awaited {
    /// Which send this is.
    ticket: u64,
    /// What was sent.
    command: ChamberCommand,
    /// Whose it was.
    origin: CommandOrigin,
    /// What the terminal said, once it said anything.
    answer: Option<CommandSent>,
}

/// What a resume puts back of one print's chamber: the target, when one
/// stands, and the fans, each with whose it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ChamberPutBack {
    /// The target and whose it is.
    pub(crate) target: Option<(f64, CommandOrigin)>,
    /// The fans' mode and whose it is.
    pub(crate) fans: (ChamberFanMode, CommandOrigin),
}

/// The chamber's first reading after a resumed print carried on.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum AfterResume {
    /// No print is being waited for.
    #[default]
    Unasked,
    /// A print carried on, and no reading has arrived since.
    Awaited,
    /// The first reading since, in degrees Celsius.
    Read(f64),
}

/// What this supervisor holds of the chamber and the heatbreak.
#[derive(Debug, Default)]
pub(crate) struct ChamberWatch {
    /// The chamber's last reading.
    chamber: Option<Timed<f64>>,
    /// The heatbreak's last reading.
    heatbreak: Option<Timed<HeaterReading>>,
    /// The first chamber reading to arrive since a resumed print carried on.
    after_resume: AfterResume,
    /// The last chamber target the host really sent the printer.
    sent_target: Option<f64>,
    /// Each open print's chamber.
    prints: BTreeMap<PrintId, PrintChamber>,
    /// The commands printobserver sent and is waiting on.
    awaited: Vec<Awaited>,
    /// The ticket the next send is given.
    next_ticket: u64,
}

/// The readings and the standing target one message is written from.
#[derive(Debug, Clone, PartialEq)]
struct Measured {
    /// The temperature that is hot.
    actual_c: Option<f64>,
    /// The target it is hot against.
    target_c: Option<f64>,
    /// Whether the chamber's target was received.
    target_sent: bool,
    /// Why the host dropped the chamber's target, when it did.
    why: Option<String>,
}

/// A temperature as a message writes it.
fn degrees(value: f64) -> String {
    let tenths = (value * 10.0).round() / 10.0;
    if (tenths - tenths.round()).abs() < f64::EPSILON {
        format!("{tenths:.0} °C")
    } else {
        format!("{tenths:.1} °C")
    }
}

/// The whole command that sends a print's chamber target again, ready to
/// paste, with this print's id and a real reason in it.
#[must_use]
pub fn resend_command(print_id: PrintId) -> String {
    format!(
        "printobserver restore-chamber --print-id {print_id} --actor operator --reason \
         \"{RESEND_REASON}\""
    )
}

/// What to do about a target the host dropped: the setting to turn on, then
/// the command that sends the target again.
///
/// The setting is named only where `why`, `OctoPrint`'s own words, says the
/// printer profile has no heated chamber.
pub(crate) fn resend_steps(print_id: PrintId, why: Option<&str>) -> String {
    let command = resend_command(print_id);
    if why.is_some_and(no_heated_chamber) {
        format!(
            "In OctoPrint, turn on \"Heated chamber\" in the printer profile, then send the \
             target again with: {command}"
        )
    } else {
        format!("Send the target again with: {command}")
    }
}

/// Whether `OctoPrint`'s own words say it refused a chamber command because
/// its printer profile has no heated chamber.
pub(crate) fn no_heated_chamber(why: &str) -> bool {
    let why = why.to_lowercase();
    // Its terminal's words, and its chamber endpoint's.
    ["no heated chamber", "not have a heated chamber"]
        .iter()
        .any(|said| why.contains(said))
}

/// The message a target the host dropped is warned with.
fn dropped_message(print_id: PrintId, target_c: Option<f64>, why: Option<&str>) -> String {
    let target = target_c.map_or_else(
        || "The chamber target".to_owned(),
        |target| format!("The chamber target of {}", degrees(target)),
    );
    let said = why.map_or_else(String::new, |why| format!(" (\"{why}\")"));
    format!(
        "{target} never reached the printer: OctoPrint did not send it{said}, so the printer's \
         chamber fans are not driven towards it. {}",
        resend_steps(print_id, why)
    )
}

/// The message a hot chamber or heatbreak is warned with.
fn hot_message(cause: ChamberHeatCause, print_id: PrintId, measured: &Measured) -> String {
    let (what, over) = match cause {
        ChamberHeatCause::HeatbreakHot => ("heatbreak", HEATBREAK_HOT_OVER_C),
        ChamberHeatCause::ChamberHot | ChamberHeatCause::TargetNotSent => {
            ("chamber", CHAMBER_HOT_OVER_C)
        }
    };
    let minutes = HOT_FOR.as_secs() / 60;
    let reads = measured.actual_c.map_or_else(String::new, |actual| {
        format!(" It reads {}.", degrees(actual))
    });
    let target = measured.target_c.map_or_else(
        || "its target".to_owned(),
        |target| format!("its {} target", degrees(target)),
    );
    let mut message = format!(
        "The {what} has been {} or more over {target} for {minutes} minutes.{reads}",
        degrees(over)
    );
    if cause == ChamberHeatCause::ChamberHot {
        if measured.target_sent {
            let _ = write!(
                message,
                " Check that the chamber's fans are running; sending the chamber's target and \
                 fan mode again hands the fans back to the printer: printobserver \
                 restore-chamber --print-id {print_id} --actor operator --reason \"The chamber \
                 ran hot\""
            );
        } else {
            let why = measured
                .why
                .as_ref()
                .map_or_else(String::new, |why| format!(" (\"{why}\")"));
            let _ = write!(
                message,
                " The printer never received that target: OctoPrint did not send it{why}. {}",
                resend_steps(print_id, measured.why.as_deref())
            );
        }
    }
    message
}

/// The message a cause that ended is cleared with.
fn cleared_message(cause: ChamberHeatCause) -> String {
    match cause {
        ChamberHeatCause::TargetNotSent => {
            "The printer has now received the chamber target.".to_owned()
        }
        ChamberHeatCause::ChamberHot => format!(
            "The chamber is back within {} of its target.",
            degrees(CHAMBER_HOT_OVER_C)
        ),
        ChamberHeatCause::HeatbreakHot => format!(
            "The heatbreak is back within {} of its target.",
            degrees(HEATBREAK_HOT_OVER_C)
        ),
    }
}

/// The key one chamber command is counted under among the file's own.
fn key_of(command: &ChamberCommand) -> String {
    match command {
        ChamberCommand::Target { target_c } => format!("target:{target_c:.1}"),
        ChamberCommand::Fans {
            mode: ChamberFanMode::Automatic,
        } => "fans:automatic".to_owned(),
        ChamberCommand::Fans {
            mode: ChamberFanMode::Percent { percent },
        } => format!("fans:{:.0}", percent.round()),
    }
}

/// Whether two chamber commands are the same, a fan speed to the whole
/// percent the printer's own duty rounds it to.
fn same_command(left: &ChamberCommand, right: &ChamberCommand) -> bool {
    match (left, right) {
        (ChamberCommand::Target { target_c: a }, ChamberCommand::Target { target_c: b }) => {
            (a - b).abs() < 0.5
        }
        (
            ChamberCommand::Fans {
                mode: ChamberFanMode::Automatic,
            },
            ChamberCommand::Fans {
                mode: ChamberFanMode::Automatic,
            },
        ) => true,
        (
            ChamberCommand::Fans {
                mode: ChamberFanMode::Percent { percent: a },
            },
            ChamberCommand::Fans {
                mode: ChamberFanMode::Percent { percent: b },
            },
        ) => (a - b).abs() <= 1.0,
        _ => false,
    }
}

/// A command as a reason or a refusal names it.
fn command_words(command: &ChamberCommand) -> String {
    match command {
        ChamberCommand::Target { target_c } => {
            format!("the chamber target of {}", degrees(*target_c))
        }
        ChamberCommand::Fans {
            mode: ChamberFanMode::Automatic,
        } => "the chamber fans' return to automatic".to_owned(),
        ChamberCommand::Fans {
            mode: ChamberFanMode::Percent { percent },
        } => format!("the chamber fans at {percent:.0} percent"),
    }
}

/// A reading in a snapshot.
fn heater(actual_c: Option<f64>, target_c: Option<f64>) -> HeaterSnapshot {
    HeaterSnapshot {
        actual_c: actual_c.map(|value| Reported::new(value, HEATER_ACTUAL_C_RANGE)),
        target_c: target_c.map(|value| Reported::new(value, HEATER_TARGET_C_RANGE)),
        offset_c: None,
    }
}

impl ChamberWatch {
    /// The chamber's reading, while it is fresh at `now`.
    fn chamber_at(&self, now: Duration) -> Option<f64> {
        self.chamber
            .filter(|reading| now.saturating_sub(reading.at) <= READING_FRESH_FOR)
            .map(|reading| reading.value)
    }

    /// The heatbreak's reading, while it is fresh at `now`.
    fn heatbreak_at(&self, now: Duration) -> Option<HeaterReading> {
        self.heatbreak
            .filter(|reading| now.saturating_sub(reading.at) <= READING_FRESH_FOR)
            .map(|reading| reading.value)
    }
}

/// A change of warning one round decided, to be written down.
#[derive(Debug, Clone, PartialEq)]
enum Change {
    /// A cause to warn about.
    Warn(ChamberHeatWarningPayload),
    /// A cause that ended.
    Clear(ChamberHeatCause),
}

impl Supervisor {
    /// What this supervisor holds of the chamber, held for one read or write.
    fn chamber_watch(&self) -> MutexGuard<'_, ChamberWatch> {
        self.chamber.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One snapshot with the chamber and the heatbreak this supervisor read
    /// off the push channel: each reading while it is fresh, and the chamber's
    /// target the last the host really sent. A printer that reported neither
    /// and was sent no target reads as it did.
    pub(crate) fn with_chamber(&self, mut snapshot: PrinterSnapshot) -> PrinterSnapshot {
        let now = self.clock().elapsed();
        let held = self.chamber_watch();
        let actual = held.chamber_at(now);
        if actual.is_some() || held.sent_target.is_some() {
            let reported = snapshot.chamber.take().unwrap_or_default();
            snapshot.chamber = Some(HeaterSnapshot {
                actual_c: actual
                    .map(|value| Reported::new(value, HEATER_ACTUAL_C_RANGE))
                    .or(reported.actual_c),
                target_c: held
                    .sent_target
                    .map(|value| Reported::new(value, HEATER_TARGET_C_RANGE))
                    .or(reported.target_c),
                offset_c: reported.offset_c,
            });
        }
        if let Some(reading) = held.heatbreak_at(now) {
            snapshot.heatbreak = Some(heater(Some(reading.actual_c), Some(reading.target_c)));
        }
        snapshot
    }

    /// The chamber, the heatbreak and the standing warnings, as one print's
    /// context states them: the chamber present once it has reported or a
    /// target stands for it, the heatbreak once it has reported, each actual
    /// `null` when it has not reported in the last minute.
    pub(crate) fn chamber_facts(
        &self,
        print_id: PrintId,
    ) -> (
        Option<ChamberFacts>,
        Option<HeatbreakFacts>,
        Vec<ChamberHeatCause>,
    ) {
        let now = self.clock().elapsed();
        let held = self.chamber_watch();
        let print = held.prints.get(&print_id).cloned().unwrap_or_default();
        let chamber = (held.chamber.is_some() || print.target.is_some()).then(|| ChamberFacts {
            actual_c: held.chamber_at(now),
            target_c: print.target.map(|target| target.value),
            target_sent: print.target.is_some_and(|target| target.sent),
            fan: print.fan.map_or(ChamberFanMode::Automatic, |fan| fan.value),
        });
        let heatbreak = held.heatbreak.map(|reading| HeatbreakFacts {
            actual_c: held.heatbreak_at(now).map(|fresh| fresh.actual_c),
            target_c: Some(reading.value.target_c),
        });
        (chamber, heatbreak, print.warned.into_iter().collect())
    }

    /// Note that a resumed print carried on now: the chamber as it did is the
    /// first reading to arrive from here on.
    pub(crate) fn read_chamber_after_resume(&self) {
        self.chamber_watch().after_resume = AfterResume::Awaited;
    }

    /// What the chamber read as a resumed print carried on: its first reading
    /// since [`Self::read_chamber_after_resume`], waited for while the push
    /// channel is open and a chamber has ever reported, for at most
    /// [`CHAMBER_READ_WAITS`] times the wait for a command to go out. Nothing
    /// when none arrived: a reading from before is never answered.
    pub(crate) async fn chamber_after_resume(&self) -> Option<f64> {
        let started = std::time::Instant::now();
        let wait = self
            .config()
            .chamber_sent_wait
            .saturating_mul(CHAMBER_READ_WAITS);
        loop {
            // Read before the chamber lock is taken, never under it.
            let channel_down = self.watch_state().channel_is_down();
            {
                let held = self.chamber_watch();
                if let AfterResume::Read(value) = held.after_resume {
                    return Some(value);
                }
                if held.chamber.is_none() || channel_down || started.elapsed() >= wait {
                    return None;
                }
            }
            if crate::delay::Delay::new(Duration::from_millis(50))
                .await
                .is_err()
            {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// The chamber's fan mode standing for one print: automatic until a
    /// command the printer received says otherwise.
    pub(crate) fn chamber_fan_standing(&self, print_id: PrintId) -> ChamberFanMode {
        self.chamber_watch()
            .prints
            .get(&print_id)
            .and_then(|print| print.fan)
            .map_or(ChamberFanMode::Automatic, |fan| fan.value)
    }

    /// What restoring one print's chamber sends: a person's own target where
    /// one of theirs followed the file's, else the file's own; and a person's
    /// own fan mode where they set one, else the fans handed back to the
    /// firmware. Fans the operator keeps are sent the mode they stand at.
    pub(crate) fn chamber_restoration(&self, print_id: PrintId) -> (Option<f64>, ChamberFanMode) {
        let kept = self.keeps(print_id, Adjustable::ChamberFan);
        let held = self.chamber_watch();
        let print = held.prints.get(&print_id).cloned().unwrap_or_default();
        (
            print.person_target.or(print.file_target),
            print
                .fan
                .filter(|_| kept)
                .map(|fan| fan.value)
                .or(print.person_fan)
                .unwrap_or(ChamberFanMode::Automatic),
        )
    }

    /// What a resume puts back of one print's chamber, when anything stands
    /// for it: the target restoring the chamber chooses, with whose it is, and
    /// the fans — a speed the agent set, still standing and not `fan_ending`,
    /// as it was, and otherwise as restoring the chamber chooses them.
    pub(crate) fn chamber_standing_for_put_back(
        &self,
        print_id: PrintId,
        fan_ending: bool,
    ) -> Option<ChamberPutBack> {
        let kept = self.keeps(print_id, Adjustable::ChamberFan);
        let held = self.chamber_watch();
        let print = held.prints.get(&print_id)?;
        if print.target.is_none() && print.fan.is_none() {
            return None;
        }
        let target = print
            .person_target
            .map(|target| (target, CommandOrigin::Operator))
            .or(print
                .file_target
                .map(|target| (target, CommandOrigin::File)));
        let fans = match (print.fan, print.person_fan) {
            (Some(fan), _) if kept && !fan_ending => (fan.value, CommandOrigin::Operator),
            (
                Some(Standing {
                    value,
                    origin: CommandOrigin::Agent,
                    ..
                }),
                _,
            ) if !fan_ending => (value, CommandOrigin::Agent),
            (_, Some(mode)) => (mode, CommandOrigin::Operator),
            _ => (ChamberFanMode::Automatic, CommandOrigin::File),
        };
        Some(ChamberPutBack { target, fans })
    }

    /// The chamber commands one chamber action sends, in order: restoring
    /// sends the target standing to be put back, when there is one, and then
    /// the fan mode; a fan speed sends that speed alone.
    pub(crate) fn chamber_commands_of(
        &self,
        action: &crate::records::PrintAction,
        print_id: PrintId,
    ) -> Vec<ChamberCommand> {
        match action {
            crate::records::PrintAction::SetChamberFan { percent, .. } => {
                vec![ChamberCommand::Fans {
                    mode: ChamberFanMode::Percent { percent: *percent },
                }]
            }
            crate::records::PrintAction::RestoreChamber { .. } => {
                let (target, mode) = self.chamber_restoration(print_id);
                target
                    .map(|target_c| ChamberCommand::Target { target_c })
                    .into_iter()
                    .chain([ChamberCommand::Fans { mode }])
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// How the chamber's fans run for one print, as far as this supervisor
    /// knows: the last mode the printer received, or on their own once the
    /// chamber has reported and nothing sent before this server started could
    /// be missing.
    pub(crate) fn chamber_fan_known(&self, print_id: PrintId) -> Option<ChamberFanMode> {
        let restarted = self.restarted_during(print_id);
        let held = self.chamber_watch();
        let print = held.prints.get(&print_id);
        print
            .and_then(|print| print.fan)
            .map(|fan| fan.value)
            .or_else(|| {
                let seen =
                    held.chamber.is_some() || print.is_some_and(|print| print.target.is_some());
                (seen && !restarted).then_some(ChamberFanMode::Automatic)
            })
    }

    /// Stand the mode the chamber's fans run in as the operator's own, who
    /// keeps it.
    pub(crate) fn chamber_fan_kept(&self, print_id: PrintId) {
        let mut held = self.chamber_watch();
        if let Some(print) = held.prints.get_mut(&print_id)
            && let Some(fan) = print.fan.as_mut()
        {
            fan.origin = CommandOrigin::Operator;
            print.person_fan = Some(fan.value);
        }
    }

    /// Stand the mode a record says the operator keeps the chamber's fans in,
    /// unless this supervisor has seen one sent since it started.
    pub(crate) fn chamber_fan_recorded(&self, print_id: PrintId, mode: ChamberFanMode) {
        let mut held = self.chamber_watch();
        let print = held.prints.entry(print_id).or_default();
        if print.fan.is_none() {
            print.fan = Some(Standing {
                value: mode,
                sent: true,
                origin: CommandOrigin::Operator,
            });
            print.person_fan = Some(mode);
        }
    }

    /// Forget one print's chamber, once it has closed.
    pub(crate) fn forget_chamber(&self, print_id: PrintId) {
        self.chamber_watch().prints.remove(&print_id);
    }

    /// Say that printobserver is about to send one chamber command for an
    /// actor, answering the ticket [`Supervisor::chamber_command_sent`] waits
    /// on.
    pub(crate) fn await_chamber_command(&self, command: ChamberCommand, class: ActorClass) -> u64 {
        let mut held = self.chamber_watch();
        let ticket = held.next_ticket;
        held.next_ticket = held.next_ticket.wrapping_add(1);
        held.awaited.push(Awaited {
            ticket,
            command,
            origin: CommandOrigin::of(class),
            answer: None,
        });
        ticket
    }

    /// What became of one chamber command printobserver sent for a print:
    /// the host's own refusal when its endpoint refused it, and otherwise what
    /// its terminal showed within [`SENT_WAIT`] — going out, dropped with its
    /// reason, or nothing at all, which is not seen. A command that
    /// went out stands for the print it was sent for, as whose it was.
    /// `unread` says what a push channel that is down leaves it at.
    pub(crate) async fn chamber_command_sent(
        &self,
        ticket: u64,
        command: &ChamberCommand,
        answered: Result<(), PrinterError>,
        print_id: PrintId,
        unread: Unread,
    ) -> Shown {
        let origin = self
            .chamber_watch()
            .awaited
            .iter()
            .find(|awaited| awaited.ticket == ticket)
            .map(|awaited| awaited.origin);
        let sent = self
            .terminal_answer(ticket, command, answered, unread)
            .await;
        if sent == Shown::Sent
            && let Some(origin) = origin
        {
            if let ChamberCommand::Target { target_c } = command {
                self.chamber_watch().sent_target = Some(*target_c);
            }
            let changes = self.stand(print_id, *command, &CommandSent::Sent, origin);
            // A warning that could not be written down is written by the next
            // command or reading that owes it: its mark was put back.
            let _ = self.write_changes(print_id, changes).await;
        }
        sent
    }

    /// What the host said of one chamber command printobserver sent: its
    /// endpoint's refusal, or what its terminal showed within the wait.
    async fn terminal_answer(
        &self,
        ticket: u64,
        command: &ChamberCommand,
        answered: Result<(), PrinterError>,
        unread: Unread,
    ) -> Shown {
        // With the push channel down there is no terminal to read, and the
        // host's own answer is all there is, unless only the terminal counts.
        let host_decides = unread == Unread::HostDecides && self.watch_state().channel_is_down();
        if answered.is_err() || host_decides {
            self.chamber_watch()
                .awaited
                .retain(|held| held.ticket != ticket);
            return answered.map_or_else(Shown::Refused, |()| Shown::Sent);
        }
        let started = std::time::Instant::now();
        let wait = self.config().chamber_sent_wait;
        loop {
            // Read before the chamber lock is taken, never under it.
            let channel_down = self.watch_state().channel_is_down();
            let answer = {
                let mut held = self.chamber_watch();
                let at = held.awaited.iter().position(|held| held.ticket == ticket);
                match at.and_then(|at| held.awaited[at].answer.clone().map(|answer| (at, answer))) {
                    Some((at, answer)) => {
                        held.awaited.remove(at);
                        Some(answer)
                    }
                    None if started.elapsed() >= wait => {
                        held.awaited.retain(|held| held.ticket != ticket);
                        return Shown::not_seen(&command_words(command), wait, channel_down);
                    }
                    None => None,
                }
            };
            match answer {
                Some(answer) => return Shown::of(answer, &command_words(command)),
                None => {
                    if crate::delay::Delay::new(Duration::from_millis(50))
                        .await
                        .is_err()
                    {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        }
    }

    /// Take one temperature report the printer pushed: keep its readings, and
    /// judge the running print's chamber and heatbreak against them.
    ///
    /// # Errors
    ///
    /// The store's own error when a warning could not be recorded.
    pub(crate) async fn note_temperatures(
        &self,
        report: TemperatureReport,
    ) -> Result<(), CoreError> {
        let now = self.clock().elapsed();
        {
            let mut held = self.chamber_watch();
            if let Some(value) = report.chamber_actual_c {
                held.chamber = Some(Timed { at: now, value });
                if held.after_resume == AfterResume::Awaited {
                    held.after_resume = AfterResume::Read(value);
                }
            }
            if let Some(value) = report.heatbreak {
                held.heatbreak = Some(Timed { at: now, value });
            }
        }
        let Some(print) = self.running_print().await? else {
            return Ok(());
        };
        let changes = self.judge_heat(print.id, now);
        self.write_changes(print.id, changes).await
    }

    /// Take one chamber command the host sent or dropped: settle a command
    /// printobserver was waiting on, and update the running print's standing
    /// target or fan mode and the warning a dropped target owes.
    ///
    /// # Errors
    ///
    /// The store's own error when the running print could not be read or a
    /// warning could not be recorded.
    pub(crate) async fn note_chamber_command(
        &self,
        command: ChamberCommand,
        sent: CommandSent,
    ) -> Result<(), CoreError> {
        let own = {
            let mut held = self.chamber_watch();
            if let (ChamberCommand::Target { target_c }, CommandSent::Sent) = (&command, &sent) {
                held.sent_target = Some(*target_c);
            }
            let waiting = held.awaited.iter_mut().find(|awaited| {
                awaited.answer.is_none() && same_command(&awaited.command, &command)
            });
            waiting.map(|awaited| {
                awaited.answer = Some(sent.clone());
                awaited.origin
            })
        };
        // A command printobserver sent stands for the print it was sent for,
        // once its action has read this answer.
        if own.is_some() {
            return Ok(());
        }
        let Some(print) = self.running_print().await? else {
            return Ok(());
        };
        let origin = self.origin_of(print.id, &command).await;
        let changes = self.stand(print.id, command, &sent, origin);
        self.write_changes(print.id, changes).await
    }

    /// Whose one chamber command the printer was sent is, when printobserver
    /// did not send it: the file's when the print's file holds it and has not
    /// already been read as having sent every one of it, a person's otherwise.
    /// While the file has not been indexed, the file's.
    async fn origin_of(&self, print_id: PrintId, command: &ChamberCommand) -> CommandOrigin {
        let Some(index) = self.print_gcode_index(print_id).await else {
            return CommandOrigin::File;
        };
        let key = key_of(command);
        let in_file = index
            .chamber_commands()
            .iter()
            .filter(|held| key_of(held) == key)
            .count();
        let mut held = self.chamber_watch();
        let read = held
            .prints
            .entry(print_id)
            .or_default()
            .file_read
            .entry(key)
            .or_default();
        if *read < in_file {
            *read += 1;
            CommandOrigin::File
        } else {
            CommandOrigin::Operator
        }
    }

    /// Stand one chamber command for a print, and decide what that changes of
    /// its warnings.
    fn stand(
        &self,
        print_id: PrintId,
        command: ChamberCommand,
        sent: &CommandSent,
        origin: CommandOrigin,
    ) -> Vec<Change> {
        let mut held = self.chamber_watch();
        let chamber = held.prints.entry(print_id).or_default();
        let went_out = matches!(sent, CommandSent::Sent);
        match command {
            ChamberCommand::Target { target_c } => {
                chamber.target = Some(Standing {
                    value: target_c,
                    sent: went_out,
                    origin,
                });
                chamber.dropped_why = match sent {
                    CommandSent::Sent => None,
                    CommandSent::Dropped { why } => Some(why.clone()),
                };
                match origin {
                    CommandOrigin::File => {
                        chamber.file_target = Some(target_c);
                        chamber.person_target = None;
                    }
                    CommandOrigin::Operator => chamber.person_target = Some(target_c),
                    CommandOrigin::Agent | CommandOrigin::System => {}
                }
            }
            // A fan mode the host dropped never reached the printer, so the
            // fans run as they did.
            ChamberCommand::Fans { .. } if !went_out => {}
            ChamberCommand::Fans { mode } => {
                chamber.fan = Some(Standing {
                    value: mode,
                    sent: true,
                    origin,
                });
                match origin {
                    CommandOrigin::File => chamber.person_fan = None,
                    CommandOrigin::Operator => chamber.person_fan = Some(mode),
                    CommandOrigin::Agent | CommandOrigin::System => {}
                }
            }
        }
        let asked = chamber.target.filter(|target| target.value > 0.0);
        let dropped = asked.is_some_and(|target| !target.sent);
        let warned = chamber.warned.contains(&ChamberHeatCause::TargetNotSent);
        let measured = Measured {
            actual_c: None,
            target_c: asked.map(|target| target.value),
            target_sent: !dropped,
            why: chamber.dropped_why.clone(),
        };
        drop(held);
        match (dropped, warned) {
            (true, false) => vec![Change::Warn(self.warning(
                print_id,
                ChamberHeatCause::TargetNotSent,
                &measured,
            ))],
            (false, true) => vec![Change::Clear(ChamberHeatCause::TargetNotSent)],
            _ => Vec::new(),
        }
    }

    /// Judge one print's chamber and heatbreak against the fresh readings at
    /// `now`: a cause reading hot for [`HOT_FOR`] is warned about once, and
    /// one warned about that reads within its margin again clears.
    fn judge_heat(&self, print_id: PrintId, now: Duration) -> Vec<Change> {
        let mut held = self.chamber_watch();
        let chamber_c = held.chamber_at(now);
        let heatbreak = held.heatbreak_at(now);
        let print = held.prints.entry(print_id).or_default();
        let target = print.target.filter(|target| target.value > 0.0);
        let mut judged = Vec::new();
        if let (Some(actual), Some(target)) = (chamber_c, target) {
            judged.push((
                ChamberHeatCause::ChamberHot,
                actual >= target.value + CHAMBER_HOT_OVER_C,
                Measured {
                    actual_c: Some(actual),
                    target_c: Some(target.value),
                    target_sent: target.sent,
                    why: print.dropped_why.clone(),
                },
            ));
        }
        if let Some(reading) = heatbreak {
            judged.push((
                ChamberHeatCause::HeatbreakHot,
                reading.actual_c >= reading.target_c + HEATBREAK_HOT_OVER_C,
                Measured {
                    actual_c: Some(reading.actual_c),
                    target_c: Some(reading.target_c),
                    target_sent: target.is_none_or(|target| target.sent),
                    why: None,
                },
            ));
        }
        let mut clear = Vec::new();
        let mut warn = Vec::new();
        for (cause, hot, measured) in judged {
            let warned = print.warned.contains(&cause);
            if !hot {
                print.hot_since.remove(&cause);
                if warned {
                    clear.push(cause);
                }
                continue;
            }
            let since = *print.hot_since.entry(cause).or_insert(now);
            if !warned && now.saturating_sub(since) >= HOT_FOR {
                warn.push((cause, measured));
            }
        }
        drop(held);
        let mut owed: Vec<Change> = clear.into_iter().map(Change::Clear).collect();
        owed.extend(
            warn.into_iter()
                .map(|(cause, measured)| Change::Warn(self.warning(print_id, cause, &measured))),
        );
        owed
    }

    /// The warning one cause is written with, its readings as they stand.
    fn warning(
        &self,
        print_id: PrintId,
        cause: ChamberHeatCause,
        measured: &Measured,
    ) -> ChamberHeatWarningPayload {
        let now = self.clock().elapsed();
        let held = self.chamber_watch();
        let heatbreak = held.heatbreak_at(now);
        let standing = held
            .prints
            .get(&print_id)
            .and_then(|print| print.target)
            .filter(|target| target.value > 0.0);
        let message = match cause {
            ChamberHeatCause::TargetNotSent => {
                dropped_message(print_id, measured.target_c, measured.why.as_deref())
            }
            ChamberHeatCause::ChamberHot | ChamberHeatCause::HeatbreakHot => {
                hot_message(cause, print_id, measured)
            }
        };
        ChamberHeatWarningPayload {
            cause,
            chamber_actual_c: held.chamber_at(now),
            heatbreak_actual_c: heatbreak.map(|reading| reading.actual_c),
            heatbreak_target_c: held.heatbreak.map(|reading| reading.value.target_c),
            target_c: standing.map(|target| target.value),
            target_sent: standing.is_none_or(|target| target.sent),
            message,
        }
    }

    /// Write each change down, a warning giving the print's agent a turn at
    /// once; each is noted as standing or ended only once it is written.
    async fn write_changes(
        &self,
        print_id: PrintId,
        changes: Vec<Change>,
    ) -> Result<(), CoreError> {
        for change in changes {
            match change {
                Change::Warn(payload) => {
                    let cause = payload.cause;
                    if !self.mark_warned(print_id, cause, true) {
                        continue;
                    }
                    let event = match self
                        .append_system_event(print_id, EventBody::of(&payload)?)
                        .await
                    {
                        Ok(event) => event,
                        Err(error) => {
                            self.mark_warned(print_id, cause, false);
                            return Err(error);
                        }
                    };
                    self.claim_turn_on(print_id, event).await?;
                }
                Change::Clear(cause) => {
                    if !self.mark_warned(print_id, cause, false) {
                        continue;
                    }
                    let payload = ChamberHeatClearedPayload {
                        cause,
                        message: cleared_message(cause),
                    };
                    if let Err(error) = self
                        .append_system_event(print_id, EventBody::of(&payload)?)
                        .await
                    {
                        self.mark_warned(print_id, cause, true);
                        return Err(error);
                    }
                }
            }
        }
        Ok(())
    }

    /// Mark one cause standing or ended for a print, answering whether that
    /// changed anything: a cause is warned about once, and cleared once.
    fn mark_warned(&self, print_id: PrintId, cause: ChamberHeatCause, standing: bool) -> bool {
        let mut held = self.chamber_watch();
        let warned = &mut held.prints.entry(print_id).or_default().warned;
        if standing {
            warned.insert(cause)
        } else {
            warned.remove(&cause)
        }
    }
}
