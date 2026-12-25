//! What the chamber's fans were read to do.
//!
//! `OctoPrint` carries no reading of a chamber's fans, so whoever can read
//! them on the printer hands the reading over ([`Supervisor::report_fans`]).
//! Only the newest report is kept, in memory, and only while it is under
//! [`READING_FRESH_FOR`] old: an older one is absent rather than shown as
//! current. It writes no event.

use core::fmt::Write as _;
use core::time::Duration;
use std::borrow::Cow;
use std::sync::{MutexGuard, PoisonError};

use printobserver_types::Timestamp;
use printobserver_types::contract::Sample;
use printobserver_types::schemars::{JsonSchema, Schema, SchemaGenerator};
use printobserver_types::serde::{Deserialize, Serialize};

use crate::chamber::READING_FRESH_FOR;
use crate::supervisor::Supervisor;

/// One fan as it was read: the power it is given and the speed it turns at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanReading {
    /// The power, in percent of full.
    percent: f64,
    /// The speed, in turns a minute.
    rpm: f64,
}

impl FanReading {
    /// One reading.
    ///
    /// # Errors
    ///
    /// Says what is wrong with a power outside 0 to 100 or a speed below 0.
    pub fn new(percent: f64, rpm: f64) -> Result<Self, String> {
        if !(0.0..=100.0).contains(&percent) {
            return Err(format!("a power of {percent}% is not from 0 to 100"));
        }
        if !(rpm.is_finite() && rpm >= 0.0) {
            return Err(format!("a speed of {rpm} rpm is not 0 or more"));
        }
        Ok(Self { percent, rpm })
    }

    /// The power, in percent of full.
    #[must_use]
    pub const fn percent(self) -> f64 {
        self.percent
    }

    /// The speed, in turns a minute.
    #[must_use]
    pub const fn rpm(self) -> f64 {
        self.rpm
    }

    /// Whether it is given power and does not turn.
    #[must_use]
    pub fn powered_but_still(self) -> bool {
        self.percent > 0.0 && self.rpm <= 0.0
    }
}

/// The chamber's fans as they were read at one instant: at least one of them,
/// each with both its power and its speed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(
    crate = "printobserver_types::serde",
    try_from = "PrinterFansFields",
    into = "PrinterFansFields"
)]
pub struct PrinterFans {
    /// When they were read.
    read_at: Timestamp,
    /// The first visible fan.
    chamber_1: Option<FanReading>,
    /// The second visible fan.
    chamber_2: Option<FanReading>,
    /// The filtration fan.
    filtration: Option<FanReading>,
}

/// The chamber's fans as they were read, on the wire: a fan's two fields come
/// together, and at least one fan is there.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(
    crate = "printobserver_types::schemars",
    rename = "PrinterFans",
    extend("x-fixed-flat-answer" = true)
)]
// llmlint: ignore[invalid_states_unrepresentable] suppressions.toml has the reason.
struct PrinterFansFields {
    /// When they were read.
    read_at: Timestamp,
    /// The first visible fan's power, in percent of full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 100))]
    chamber_1_percent: Option<f64>,
    /// The first visible fan's speed, in turns a minute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0))]
    chamber_1_rpm: Option<f64>,
    /// The second visible fan's power, in percent of full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 100))]
    chamber_2_percent: Option<f64>,
    /// The second visible fan's speed, in turns a minute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0))]
    chamber_2_rpm: Option<f64>,
    /// The filtration fan's power, in percent of full.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0, max = 100))]
    filtration_percent: Option<f64>,
    /// The filtration fan's speed, in turns a minute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0))]
    filtration_rpm: Option<f64>,
}

/// One fan's reading from its two fields, which come together or not at all.
fn fan(name: &str, percent: Option<f64>, rpm: Option<f64>) -> Result<Option<FanReading>, String> {
    match (percent, rpm) {
        (None, None) => Ok(None),
        (Some(percent), Some(rpm)) => FanReading::new(percent, rpm)
            .map(Some)
            .map_err(|wrong| format!("`{name}`: {wrong}")),
        (Some(_), None) => Err(format!("`{name}_percent` comes with no `{name}_rpm`")),
        (None, Some(_)) => Err(format!("`{name}_rpm` comes with no `{name}_percent`")),
    }
}

impl TryFrom<PrinterFansFields> for PrinterFans {
    type Error = String;

    fn try_from(fields: PrinterFansFields) -> Result<Self, Self::Error> {
        let read = Self {
            read_at: fields.read_at,
            chamber_1: fan("chamber_1", fields.chamber_1_percent, fields.chamber_1_rpm)?,
            chamber_2: fan("chamber_2", fields.chamber_2_percent, fields.chamber_2_rpm)?,
            filtration: fan(
                "filtration",
                fields.filtration_percent,
                fields.filtration_rpm,
            )?,
        };
        if read.fans().next().is_none() {
            return Err("a report reads at least one fan, and this one reads none".to_owned());
        }
        Ok(read)
    }
}

impl From<PrinterFans> for PrinterFansFields {
    fn from(read: PrinterFans) -> Self {
        Self {
            read_at: read.read_at,
            chamber_1_percent: read.chamber_1.map(FanReading::percent),
            chamber_1_rpm: read.chamber_1.map(FanReading::rpm),
            chamber_2_percent: read.chamber_2.map(FanReading::percent),
            chamber_2_rpm: read.chamber_2.map(FanReading::rpm),
            filtration_percent: read.filtration.map(FanReading::percent),
            filtration_rpm: read.filtration.map(FanReading::rpm),
        }
    }
}

impl JsonSchema for PrinterFans {
    fn schema_name() -> Cow<'static, str> {
        PrinterFansFields::schema_name()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        PrinterFansFields::json_schema(generator)
    }
}

impl PrinterFans {
    /// When they were read.
    #[must_use]
    pub const fn read_at(&self) -> Timestamp {
        self.read_at
    }

    /// Each fan read, by the name its fields carry it under.
    fn fans(&self) -> impl Iterator<Item = (&'static str, FanReading)> {
        [
            ("chamber_1", self.chamber_1),
            ("chamber_2", self.chamber_2),
            ("filtration", self.filtration),
        ]
        .into_iter()
        .filter_map(|(name, read)| Some((name, read?)))
    }

    /// The reading in the short form a turn's facts carry: a fan's speed, that
    /// it is off, or, plainly, that it is given power and does not turn.
    #[must_use]
    pub fn in_short(&self) -> String {
        let mut said = String::new();
        for (name, read) in self.fans() {
            if !said.is_empty() {
                said.push_str(", ");
            }
            let _ = if read.powered_but_still() {
                write!(said, "{name} {}% NOT TURNING", read.percent)
            } else if read.rpm > 0.0 {
                write!(said, "{name} {} rpm", read.rpm)
            } else {
                write!(said, "{name} off")
            };
        }
        said
    }
}

impl Sample for PrinterFans {
    fn sample_full() -> Self {
        Self {
            read_at: Timestamp::sample_full(),
            chamber_1: Some(FanReading {
                percent: 0.0,
                rpm: 0.0,
            }),
            chamber_2: Some(FanReading {
                percent: 0.0,
                rpm: 0.0,
            }),
            filtration: Some(FanReading {
                percent: 55.0,
                rpm: 1_800.0,
            }),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            chamber_1: None,
            chamber_2: None,
            ..Self::sample_full()
        }
    }
}

/// The newest report, while it is fresh.
#[derive(Debug, Default)]
pub(crate) struct FanWatch {
    /// The report, and when it stops being fresh on
    /// [`Clock::paced`](crate::Clock::paced), which nothing steps.
    newest: Option<(PrinterFans, Duration)>,
}

impl Supervisor {
    /// The newest report, held for one read or write.
    fn fan_watch(&self) -> MutexGuard<'_, FanWatch> {
        self.fans.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take one report of the chamber's fans, answering the newest report now
    /// held: one read before the report already held replaces nothing.
    ///
    /// # Errors
    ///
    /// Says why a report read in the future or over [`READING_FRESH_FOR`] ago
    /// is refused.
    pub fn report_fans(&self, report: PrinterFans) -> Result<PrinterFans, String> {
        let now = self.clock().now();
        let Ok(age) = (*now.as_utc() - *report.read_at.as_utc()).to_std() else {
            return Err(format!(
                "`read_at` is {}, which is later than this server's clock, {now}",
                report.read_at
            ));
        };
        if age > READING_FRESH_FOR {
            return Err(format!(
                "`read_at` is {} seconds ago, and a reading over {} seconds old is not current: \
                 read the fans again and report them at once",
                age.as_secs(),
                READING_FRESH_FOR.as_secs()
            ));
        }
        let fresh_until = self.clock().paced() + READING_FRESH_FOR.saturating_sub(age);
        let mut watch = self.fan_watch();
        match watch.newest {
            Some((newest, _)) if newest.read_at > report.read_at => Ok(newest),
            _ => {
                watch.newest = Some((report, fresh_until));
                Ok(report)
            }
        }
    }

    /// The newest report, while it is under [`READING_FRESH_FOR`] old.
    pub(crate) fn printer_fans(&self) -> Option<PrinterFans> {
        let now = self.clock().paced();
        self.fan_watch()
            .newest
            .filter(|(_, fresh_until)| now < *fresh_until)
            .map(|(report, _)| report)
    }
}
