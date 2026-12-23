//! The types this port declares into the schema set — the three snapshots,
//! the closed set of adjustables, how a chamber's fans run, input shaping as a
//! command sets it, and the facts
//! of a file, the filament it uses and what it printed — each with its
//! canonical values.
//!
//! Shared by the `schemas` test, which reconciles the checked-in schema files
//! against them, and the `ranges` test, which drives every ranged field of them
//! at its boundary — so the two read one list rather than each keeping its own.

use printobserver_printer_api::{
    Adjustable, ChamberFanMode, ErrorSource, FileFacts, FilePrint, Footprint, HeaterSnapshot,
    InputShaping, JobError, JobSnapshot, PauseTransition, PrintedExtent, PrinterSnapshot,
    ShapedAxis, ToolFilament,
};
use printobserver_types::contract::TypeContract;

/// Every type this port declares into the schema set.
pub fn declared() -> Vec<TypeContract> {
    vec![
        TypeContract::of::<Adjustable>("Adjustable"),
        TypeContract::of::<ChamberFanMode>("ChamberFanMode"),
        TypeContract::of::<ErrorSource>("ErrorSource"),
        TypeContract::of::<FileFacts>("FileFacts"),
        TypeContract::of::<FilePrint>("FilePrint"),
        TypeContract::of::<Footprint>("Footprint"),
        TypeContract::of::<HeaterSnapshot>("HeaterSnapshot"),
        TypeContract::of::<InputShaping>("InputShaping"),
        TypeContract::of::<JobError>("JobError"),
        TypeContract::of::<JobSnapshot>("JobSnapshot"),
        TypeContract::of::<PauseTransition>("PauseTransition"),
        TypeContract::of::<PrintedExtent>("PrintedExtent"),
        TypeContract::of::<PrinterSnapshot>("PrinterSnapshot"),
        TypeContract::of::<ShapedAxis>("ShapedAxis"),
        TypeContract::of::<ToolFilament>("ToolFilament"),
    ]
}

/// The contract for one declared type, by name.
///
/// # Panics
///
/// Panics when this port declares no type of that name.
pub fn contract(type_name: &str) -> TypeContract {
    declared()
        .into_iter()
        .find(|entry| entry.name == type_name)
        .unwrap_or_else(|| panic!("{type_name} is declared"))
}
