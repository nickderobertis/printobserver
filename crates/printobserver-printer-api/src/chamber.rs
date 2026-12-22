//! The chamber's fans, in the words of the printer domain.
//!
//! A printer with an enclosed chamber runs its fans either on its own — the
//! firmware drives them towards the chamber's target — or at a speed it was
//! given. [`ChamberFanMode`] is that pair, and is what a chamber command, the
//! standing fan mode of a print and the agent's facts each name.

use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};

/// How the chamber's fans run.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    crate = "printobserver_types::serde",
    tag = "mode",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[schemars(crate = "printobserver_types::schemars")]
pub enum ChamberFanMode {
    /// On their own: the firmware drives them towards the chamber's target,
    /// and runs none while there is no target.
    Automatic,
    /// Held at a speed.
    Percent {
        /// The speed, in percent of full.
        percent: f64,
    },
}

impl Sample for ChamberFanMode {
    fn sample_full() -> Self {
        Self::Automatic
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::Percent { percent: 40.0 }]
    }
}
