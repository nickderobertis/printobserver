//! The types this crate declares emit their schemas, and the event kinds among
//! them are marked with their kinds.
//!
//! The `printobserver-types:schemas` graph target runs this beside the other
//! declaring crates' `schemas` tests: with `PRINTOBSERVER_SCHEMAS=write` it
//! writes every schema under `schemas/printobserver-core/`, and without it
//! refuses a tree whose checked-in schema no longer matches what the types
//! generate. Each kind's schema carries the `x-event-kind` marker naming the
//! kind, and the marker is written from the payload type's own `KIND` —
//! nothing here spells a kind name a second time.
//!
//! The print's context is this crate's declaration too, so the fields it
//! carries, the round trip of its canonical values and the absent-optional
//! rule are walked here over it; so are the two shapes the store traits carry
//! across a process boundary, the event draft and the history query; and so
//! are this domain's own records and identifiers, whose fields and wire forms
//! the `records` test walks over the same list.

#[path = "support/records.rs"]
mod records;
#[path = "support/schema_files.rs"]
mod schema_files;

use printobserver_core::store::{EventDraft, HistoryQuery};
use printobserver_core::{
    ActionExecutedPayload, ActionRejectedPayload, ActionRequestedPayload, AgentAssessmentPayload,
    AgentStopUnactedPayload, BedClearActor, BedClearAssertedPayload, BedFacts,
    CameraDegradedPayload, CameraLookPayload, CameraRetryPayload, CameraView, ChamberFacts,
    ChamberHeatCause, ChamberHeatClearedPayload, ChamberHeatWarningPayload, ChargePendedPayload,
    DetectorHealth, DetectorHealthChangedPayload, DetectorHealthStatus, DetectorStatus,
    FilamentChangePlannedReachedPayload, FilamentChangePlannedResumedPayload,
    FilamentChangeSignalledPayload, FilamentConsumedPayload, FileTallyRebaselinedPayload,
    FrameCause, GcodeIndexedPayload, HeatbreakFacts, HeatedTool, InterventionExpiredPayload,
    LastResume, Look, NozzleAnswer, NozzleFollowOutcome, NozzleFollowedSpeedPayload,
    OperatorAcknowledgementPayload, PeriodicObservationPayload, PlannedChangeTrigger,
    PortFailurePayload, PortFailureSite, PositionFreshness, PreflightCheckedPayload, PrintContext,
    PrintEndedPayload, PrintPausedPayload, PrintResumedPayload, PrintStartedPayload,
    PrintUntrackedPayload, PrinterConnectionChangedPayload, PrinterResetPayload, PrinterStop,
    PrinterStopCause, PrinterStopEndedPayload, PrinterStopHolder, PrinterStopReachedPayload,
    PrinterStopWaitingPayload, RebaselineDisposition, RecoveryExecutedPayload,
    RecoveryRejectedPayload, RecoveryRequestedPayload, ResumeRoute, ResumedBy, ResumedOver,
    ScoringVerdict, SignalPosition, SpoolAdjustedPayload, SpoolCommandRejectedPayload,
    SpoolLoadedPayload, SpoolRegisteredPayload, SpoolRetiredPayload, SpoolUnloadedPayload,
    SpoolUnverifiedPayload, TIMELINE_KINDS, TurnCheckImage, UnaccountedPrintPayload,
    UnattendedPrinterActivityPayload, agent_source, operator_source, system_source,
};
use printobserver_core::{
    AgentContext, AgentEvent, AgentHeater, AgentPlannedChange, AgentPrint, AgentPrinter,
    AgentSlicerPlan, PlanFact, PlanMismatch, PlannedChange, PlannedChangeKind, PlannedChanges,
    PlannedSegment, Rise, SetValue, SlicerPlan,
};
use printobserver_core::{
    HeaterReadiness, NozzleReadiness, PlannedRestore, RestoreOutcome, Restored, RestoredCelsius,
    RestoredFans, RestoredItem, RestoredPercent, RestoredShaping, RestoredSource, ResumeCheck,
    ResumeHolder, ResumeNextStep, ResumeReason, ResumeRestoredPayload, StoppedBy,
};
use printobserver_core::{HeldSetting, HeldValue, PrinterFans, SettingHeldPayload};
use printobserver_types::contract::{Sample, TypeContract, schema_of};
use printobserver_types::serde_json::Value;
use printobserver_types::{
    EVENT_KIND_MARKER, EventBody, EventPayload, WireField, event_schema_of, wire_fields,
};
use schema_files::reconcile;

/// The print's context, with its canonical values.
fn print_context() -> TypeContract {
    TypeContract::of::<PrintContext>("PrintContext")
}

/// A fresh look at a print, which the look operation answers, with its
/// canonical values.
fn look() -> TypeContract {
    TypeContract::of::<Look>("Look")
}

/// One kind this crate declares: its schema, its marker, and its samples.
struct DeclaredKind {
    /// The type's own name, which is also its schema's file name.
    name: &'static str,
    /// The kind it is written under.
    kind: &'static str,
    /// The marked schema it emits.
    schema: Value,
    /// Every canonical value, rendered as a body and read back as the type.
    round_trips: fn() -> Vec<bool>,
    /// Every canonical value, in its wire form.
    values: fn() -> Vec<Value>,
}

/// One kind, from its payload type.
fn kind_of<P: EventPayload + Sample + PartialEq>(name: &'static str) -> DeclaredKind {
    fn round_trips<P: EventPayload + Sample + PartialEq>() -> Vec<bool> {
        let mut samples = vec![P::sample_full(), P::sample_minimal()];
        samples.extend(P::sample_alternates());
        samples
            .iter()
            .map(|sample| {
                let body = EventBody::of(sample).expect("a payload renders");
                body.kind.as_str() == P::KIND
                    && body.read::<P>().expect("under its own kind").ok().as_ref() == Some(sample)
            })
            .collect()
    }
    fn values<P: EventPayload + Sample>() -> Vec<Value> {
        let mut samples = vec![P::sample_full(), P::sample_minimal()];
        samples.extend(P::sample_alternates());
        samples
            .iter()
            .map(|sample| EventBody::of(sample).expect("a payload renders").payload)
            .collect()
    }
    DeclaredKind {
        name,
        kind: P::KIND,
        schema: event_schema_of::<P>(),
        round_trips: round_trips::<P>,
        values: values::<P>,
    }
}

/// Every kind this crate declares.
fn declared_kinds() -> Vec<DeclaredKind> {
    vec![
        kind_of::<ActionRequestedPayload>("ActionRequestedPayload"),
        kind_of::<ActionExecutedPayload>("ActionExecutedPayload"),
        kind_of::<ActionRejectedPayload>("ActionRejectedPayload"),
        kind_of::<InterventionExpiredPayload>("InterventionExpiredPayload"),
        kind_of::<AgentAssessmentPayload>("AgentAssessmentPayload"),
        kind_of::<AgentStopUnactedPayload>("AgentStopUnactedPayload"),
        kind_of::<OperatorAcknowledgementPayload>("OperatorAcknowledgementPayload"),
        kind_of::<PortFailurePayload>("PortFailurePayload"),
        kind_of::<CameraLookPayload>("CameraLookPayload"),
        kind_of::<PeriodicObservationPayload>("PeriodicObservationPayload"),
        kind_of::<CameraDegradedPayload>("CameraDegradedPayload"),
        kind_of::<CameraRetryPayload>("CameraRetryPayload"),
        kind_of::<GcodeIndexedPayload>("GcodeIndexedPayload"),
        kind_of::<FilamentChangePlannedReachedPayload>("FilamentChangePlannedReachedPayload"),
        kind_of::<FilamentChangePlannedResumedPayload>("FilamentChangePlannedResumedPayload"),
        kind_of::<PrinterStopReachedPayload>("PrinterStopReachedPayload"),
        kind_of::<PrinterStopWaitingPayload>("PrinterStopWaitingPayload"),
        kind_of::<PrinterStopEndedPayload>("PrinterStopEndedPayload"),
        kind_of::<ChamberHeatWarningPayload>("ChamberHeatWarningPayload"),
        kind_of::<ChamberHeatClearedPayload>("ChamberHeatClearedPayload"),
        kind_of::<NozzleFollowedSpeedPayload>("NozzleFollowedSpeedPayload"),
        kind_of::<PrintPausedPayload>("PrintPausedPayload"),
        kind_of::<PrintResumedPayload>("PrintResumedPayload"),
        kind_of::<ResumeRestoredPayload>("ResumeRestoredPayload"),
        kind_of::<SettingHeldPayload>("SettingHeldPayload"),
        kind_of::<PrintStartedPayload>("PrintStartedPayload"),
        kind_of::<PrintEndedPayload>("PrintEndedPayload"),
        kind_of::<FilamentConsumedPayload>("FilamentConsumedPayload"),
        kind_of::<SpoolRegisteredPayload>("SpoolRegisteredPayload"),
        kind_of::<SpoolLoadedPayload>("SpoolLoadedPayload"),
        kind_of::<SpoolUnloadedPayload>("SpoolUnloadedPayload"),
        kind_of::<SpoolAdjustedPayload>("SpoolAdjustedPayload"),
        kind_of::<SpoolRetiredPayload>("SpoolRetiredPayload"),
        kind_of::<SpoolCommandRejectedPayload>("SpoolCommandRejectedPayload"),
        kind_of::<SpoolUnverifiedPayload>("SpoolUnverifiedPayload"),
        kind_of::<FilamentChangeSignalledPayload>("FilamentChangeSignalledPayload"),
        kind_of::<UnaccountedPrintPayload>("UnaccountedPrintPayload"),
        kind_of::<PreflightCheckedPayload>("PreflightCheckedPayload"),
        kind_of::<ChargePendedPayload>("ChargePendedPayload"),
        kind_of::<PrintUntrackedPayload>("PrintUntrackedPayload"),
        kind_of::<FileTallyRebaselinedPayload>("FileTallyRebaselinedPayload"),
        kind_of::<PrinterConnectionChangedPayload>("PrinterConnectionChangedPayload"),
        kind_of::<PrinterResetPayload>("PrinterResetPayload"),
        kind_of::<UnattendedPrinterActivityPayload>("UnattendedPrinterActivityPayload"),
        kind_of::<DetectorHealthChangedPayload>("DetectorHealthChangedPayload"),
        kind_of::<RecoveryRequestedPayload>("RecoveryRequestedPayload"),
        kind_of::<RecoveryExecutedPayload>("RecoveryExecutedPayload"),
        kind_of::<RecoveryRejectedPayload>("RecoveryRejectedPayload"),
        kind_of::<BedClearAssertedPayload>("BedClearAssertedPayload"),
    ]
}

/// The schemas of what a printer stop and a resume read as, beside their
/// event kinds.
fn printer_stop_schemas() -> [(String, Value); 7] {
    [
        ("LastResume.json".to_owned(), schema_of::<LastResume>()),
        ("ResumeRoute.json".to_owned(), schema_of::<ResumeRoute>()),
        ("ResumedBy.json".to_owned(), schema_of::<ResumedBy>()),
        ("ResumedOver.json".to_owned(), schema_of::<ResumedOver>()),
        ("PrinterStop.json".to_owned(), schema_of::<PrinterStop>()),
        (
            "PrinterStopCause.json".to_owned(),
            schema_of::<PrinterStopCause>(),
        ),
        (
            "PrinterStopHolder.json".to_owned(),
            schema_of::<PrinterStopHolder>(),
        ),
    ]
}

/// The schemas of what the chamber and the heatbreak read as, beside their two
/// event kinds, of what the speed rule answers beside its own, and of what
/// the bed's height and the camera's verdict read as.
fn chamber_schemas() -> [(String, Value); 7] {
    [
        (
            "NozzleFollowOutcome.json".to_owned(),
            schema_of::<NozzleFollowOutcome>(),
        ),
        ("NozzleAnswer.json".to_owned(), schema_of::<NozzleAnswer>()),
        ("BedFacts.json".to_owned(), schema_of::<BedFacts>()),
        ("CameraView.json".to_owned(), schema_of::<CameraView>()),
        ("ChamberFacts.json".to_owned(), schema_of::<ChamberFacts>()),
        (
            "HeatbreakFacts.json".to_owned(),
            schema_of::<HeatbreakFacts>(),
        ),
        (
            "ChamberHeatCause.json".to_owned(),
            schema_of::<ChamberHeatCause>(),
        ),
    ]
}

/// The schemas of what a resume puts back and of the check before one, beside
/// the event kind a putting back is recorded as.
fn resume_restore_schemas() -> [(String, Value); 16] {
    [
        ("Restored.json".to_owned(), schema_of::<Restored>()),
        (
            "RestoredCelsius.json".to_owned(),
            schema_of::<RestoredCelsius>(),
        ),
        (
            "RestoredPercent.json".to_owned(),
            schema_of::<RestoredPercent>(),
        ),
        ("RestoredFans.json".to_owned(), schema_of::<RestoredFans>()),
        (
            "RestoredShaping.json".to_owned(),
            schema_of::<RestoredShaping>(),
        ),
        ("ResumeCheck.json".to_owned(), schema_of::<ResumeCheck>()),
        (
            "ResumeNextStep.json".to_owned(),
            schema_of::<ResumeNextStep>(),
        ),
        ("ResumeReason.json".to_owned(), schema_of::<ResumeReason>()),
        ("ResumeHolder.json".to_owned(), schema_of::<ResumeHolder>()),
        ("StoppedBy.json".to_owned(), schema_of::<StoppedBy>()),
        (
            "NozzleReadiness.json".to_owned(),
            schema_of::<NozzleReadiness>(),
        ),
        (
            "HeaterReadiness.json".to_owned(),
            schema_of::<HeaterReadiness>(),
        ),
        (
            "PlannedRestore.json".to_owned(),
            schema_of::<PlannedRestore>(),
        ),
        ("RestoredItem.json".to_owned(), schema_of::<RestoredItem>()),
        (
            "RestoredSource.json".to_owned(),
            schema_of::<RestoredSource>(),
        ),
        (
            "RestoreOutcome.json".to_owned(),
            schema_of::<RestoreOutcome>(),
        ),
    ]
}

/// The schemas of what the operator keeps of a print's settings and of what
/// the chamber's fans were read to do.
fn held_and_fan_schemas() -> [(String, Value); 3] {
    [
        ("HeldSetting.json".to_owned(), schema_of::<HeldSetting>()),
        ("HeldValue.json".to_owned(), schema_of::<HeldValue>()),
        ("PrinterFans.json".to_owned(), schema_of::<PrinterFans>()),
    ]
}

/// The schemas this crate declares, by the file name each is written under.
fn generated() -> Vec<(String, Value)> {
    let mut entries: Vec<(String, Value)> = declared_kinds()
        .into_iter()
        .map(|declared| (format!("{}.json", declared.name), declared.schema))
        .collect();
    entries.push((
        "PortFailureSite.json".to_owned(),
        schema_of::<PortFailureSite>(),
    ));

    entries.push((
        "RebaselineDisposition.json".to_owned(),
        schema_of::<RebaselineDisposition>(),
    ));
    entries.push((
        "PositionFreshness.json".to_owned(),
        schema_of::<PositionFreshness>(),
    ));
    entries.push((
        "SignalPosition.json".to_owned(),
        schema_of::<SignalPosition>(),
    ));
    entries.push(("FrameCause.json".to_owned(), schema_of::<FrameCause>()));
    entries.push(("HeatedTool.json".to_owned(), schema_of::<HeatedTool>()));
    entries.push((
        "TurnCheckImage.json".to_owned(),
        schema_of::<TurnCheckImage>(),
    ));
    entries.push((
        "DetectorStatus.json".to_owned(),
        schema_of::<DetectorStatus>(),
    ));
    entries.push((
        "DetectorHealth.json".to_owned(),
        schema_of::<DetectorHealth>(),
    ));
    entries.push((
        "DetectorHealthStatus.json".to_owned(),
        schema_of::<DetectorHealthStatus>(),
    ));
    entries.push((
        "BedClearActor.json".to_owned(),
        schema_of::<BedClearActor>(),
    ));
    entries.push(("SlicerPlan.json".to_owned(), schema_of::<SlicerPlan>()));
    entries.push((
        "PlannedChange.json".to_owned(),
        schema_of::<PlannedChange>(),
    ));
    entries.push((
        "PlannedChangeKind.json".to_owned(),
        schema_of::<PlannedChangeKind>(),
    ));
    entries.push((
        "PlannedSegment.json".to_owned(),
        schema_of::<PlannedSegment>(),
    ));
    entries.push((
        "PlannedChanges.json".to_owned(),
        schema_of::<PlannedChanges>(),
    ));
    entries.push((
        "PlannedChangeTrigger.json".to_owned(),
        schema_of::<PlannedChangeTrigger>(),
    ));
    entries.push(("SetValue.json".to_owned(), schema_of::<SetValue>()));
    entries.push(("Rise.json".to_owned(), schema_of::<Rise>()));
    entries.push(("AgentContext.json".to_owned(), schema_of::<AgentContext>()));
    entries.push(("AgentPrint.json".to_owned(), schema_of::<AgentPrint>()));
    entries.push(("AgentPrinter.json".to_owned(), schema_of::<AgentPrinter>()));
    entries.push(("AgentHeater.json".to_owned(), schema_of::<AgentHeater>()));
    entries.push(("AgentEvent.json".to_owned(), schema_of::<AgentEvent>()));
    entries.push((
        "AgentSlicerPlan.json".to_owned(),
        schema_of::<AgentSlicerPlan>(),
    ));
    entries.push((
        "AgentPlannedChange.json".to_owned(),
        schema_of::<AgentPlannedChange>(),
    ));
    entries.push(("PlanMismatch.json".to_owned(), schema_of::<PlanMismatch>()));
    entries.push(("PlanFact.json".to_owned(), schema_of::<PlanFact>()));
    entries.extend(printer_stop_schemas());
    entries.extend(chamber_schemas());
    entries.extend(resume_restore_schemas());
    entries.extend(held_and_fan_schemas());
    let context = print_context();
    entries.push((format!("{}.json", context.name), context.schema()));
    let look = look();
    entries.push((format!("{}.json", look.name), look.schema()));
    entries.push(("EventDraft.json".to_owned(), schema_of::<EventDraft>()));
    entries.push(("HistoryQuery.json".to_owned(), schema_of::<HistoryQuery>()));
    entries.extend(
        records::declared()
            .into_iter()
            .map(|entry| (format!("{}.json", entry.name), entry.schema())),
    );
    entries
}

/// The checked-in schemas of this crate are what its types generate.
#[test]
fn the_checked_in_schemas_are_what_the_types_generate() {
    let findings = reconcile("printobserver-core", &generated());
    assert!(
        findings.is_empty(),
        "the checked-in schemas have drifted:\n{}",
        findings.join("\n")
    );
}

/// Each kind is written under the name the vocabulary has always used, and its
/// schema's marker is that name.
#[test]
fn each_kind_is_written_under_its_own_name() {
    let names: Vec<(&str, &str)> = declared_kinds()
        .iter()
        .map(|declared| (declared.name, declared.kind))
        .collect();
    assert_eq!(
        names,
        [
            ("ActionRequestedPayload", "action_requested"),
            ("ActionExecutedPayload", "action_executed"),
            ("ActionRejectedPayload", "action_rejected"),
            ("InterventionExpiredPayload", "intervention_expired"),
            ("AgentAssessmentPayload", "agent_assessment"),
            ("AgentStopUnactedPayload", "agent_stop_unacted"),
            ("OperatorAcknowledgementPayload", "operator_acknowledgement"),
            ("PortFailurePayload", "port_failure"),
            ("CameraLookPayload", "camera_look"),
            ("PeriodicObservationPayload", "periodic_observation"),
            ("CameraDegradedPayload", "camera_degraded"),
            ("CameraRetryPayload", "camera_retry"),
            ("GcodeIndexedPayload", "gcode_indexed"),
            (
                "FilamentChangePlannedReachedPayload",
                "filament_change_planned_reached"
            ),
            (
                "FilamentChangePlannedResumedPayload",
                "filament_change_planned_resumed"
            ),
            ("PrinterStopReachedPayload", "printer_stop_reached"),
            ("PrinterStopWaitingPayload", "printer_stop_waiting"),
            ("PrinterStopEndedPayload", "printer_stop_ended"),
            ("ChamberHeatWarningPayload", "chamber_heat_warning"),
            ("ChamberHeatClearedPayload", "chamber_heat_cleared"),
            ("NozzleFollowedSpeedPayload", "nozzle_followed_speed"),
            ("PrintPausedPayload", "print_paused"),
            ("PrintResumedPayload", "print_resumed"),
            ("ResumeRestoredPayload", "resume_restored"),
            ("SettingHeldPayload", "setting_held"),
            ("PrintStartedPayload", "print_started"),
            ("PrintEndedPayload", "print_ended"),
            ("FilamentConsumedPayload", "filament_consumed"),
            ("SpoolRegisteredPayload", "spool_registered"),
            ("SpoolLoadedPayload", "spool_loaded"),
            ("SpoolUnloadedPayload", "spool_unloaded"),
            ("SpoolAdjustedPayload", "spool_adjusted"),
            ("SpoolRetiredPayload", "spool_retired"),
            ("SpoolCommandRejectedPayload", "spool_command_rejected"),
            ("SpoolUnverifiedPayload", "spool_unverified"),
            (
                "FilamentChangeSignalledPayload",
                "filament_change_signalled"
            ),
            ("UnaccountedPrintPayload", "unaccounted_print"),
            ("PreflightCheckedPayload", "preflight_checked"),
            ("ChargePendedPayload", "charge_pended"),
            ("PrintUntrackedPayload", "print_untracked"),
            ("FileTallyRebaselinedPayload", "file_tally_rebaselined"),
            (
                "PrinterConnectionChangedPayload",
                "printer_connection_changed"
            ),
            ("PrinterResetPayload", "printer_reset"),
            (
                "UnattendedPrinterActivityPayload",
                "unattended_printer_activity"
            ),
            ("DetectorHealthChangedPayload", "detector_health_changed"),
            ("RecoveryRequestedPayload", "recovery_requested"),
            ("RecoveryExecutedPayload", "recovery_executed"),
            ("RecoveryRejectedPayload", "recovery_rejected"),
            ("BedClearAssertedPayload", "bed_clear_asserted"),
        ]
    );
    for declared in declared_kinds() {
        assert_eq!(
            declared.schema[EVENT_KIND_MARKER].as_str(),
            Some(declared.kind),
            "{}'s schema is marked with another kind",
            declared.name
        );
        assert_eq!(
            declared.schema["title"].as_str(),
            Some(declared.name),
            "{}'s schema is titled otherwise",
            declared.name
        );
    }
}

/// The printer timeline is exactly the twenty-four kinds the ledger, the
/// printer watch and recovery declare, and the server's camera check, in the order the contract lists them,
/// each written under its payload's own kind.
#[test]
fn the_timeline_is_exactly_the_ledgers_the_watchs_and_recoverys_kinds() {
    let ledger: Vec<&str> = declared_kinds()
        .iter()
        .skip_while(|declared| declared.name != "PrintStartedPayload")
        .map(|declared| declared.kind)
        .collect();
    // The last is the server's camera check, whose payload carries the
    // server's own fit and so is declared there rather than here.
    assert_eq!(TIMELINE_KINDS[..TIMELINE_KINDS.len() - 1].to_vec(), ledger);
    assert_eq!(
        TIMELINE_KINDS,
        [
            "print_started",
            "print_ended",
            "filament_consumed",
            "spool_registered",
            "spool_loaded",
            "spool_unloaded",
            "spool_adjusted",
            "spool_retired",
            "spool_command_rejected",
            "spool_unverified",
            "filament_change_signalled",
            "unaccounted_print",
            "preflight_checked",
            "charge_pended",
            "print_untracked",
            "file_tally_rebaselined",
            "printer_connection_changed",
            "printer_reset",
            "unattended_printer_activity",
            "detector_health_changed",
            "recovery_requested",
            "recovery_executed",
            "recovery_rejected",
            "bed_clear_asserted",
            "camera_checked",
        ]
    );
}

/// Every canonical value of every kind is one its own generated schema admits.
#[test]
fn every_canonical_value_of_every_kind_validates_against_its_schema() {
    for declared in declared_kinds() {
        let validator =
            jsonschema::validator_for(&declared.schema).expect("the generated schema compiles");
        for value in (declared.values)() {
            assert!(
                validator.is_valid(&value),
                "{}'s schema refused {value}",
                declared.name
            );
        }
    }
}

/// Every canonical value of every kind reads back under its own kind.
#[test]
fn every_canonical_value_reads_back_under_its_own_kind() {
    for declared in declared_kinds() {
        let outcomes = (declared.round_trips)();
        assert!(
            !outcomes.is_empty() && outcomes.iter().all(|held| *held),
            "{} does not read back under its own kind: {outcomes:?}",
            declared.name
        );
    }
}

/// Nothing reads back under another of this crate's kinds.
#[test]
fn nothing_reads_back_under_another_kind() {
    let body = EventBody::of(&PortFailurePayload::sample_full()).expect("a payload renders");
    assert!(body.read::<ActionExecutedPayload>().is_none());
    assert!(body.read::<AgentAssessmentPayload>().is_none());
    assert!(body.read::<PortFailurePayload>().is_some());
}

/// The three source names are the ones the history has always carried.
#[test]
fn the_source_names_are_the_ones_the_history_carries() {
    assert_eq!(system_source().as_str(), "system");
    assert_eq!(operator_source().as_str(), "operator");
    assert_eq!(agent_source().as_str(), "agent");
}

/// The field the contract states, as a name, what it is, and whether it is
/// required.
fn field(name: &str, descriptor: &str, required: bool) -> WireField {
    WireField {
        name: name.to_owned(),
        descriptor: descriptor.to_owned(),
        required,
    }
}

/// The print's context carries exactly the fields the contract states.
#[test]
fn the_print_context_carries_exactly_the_stated_fields() {
    let context = print_context();
    assert_eq!(
        wire_fields(&context.schema()),
        vec![
            field("bed", "BedFacts", false),
            field("bounds", "EffectiveBounds", true),
            field("camera_view", "CameraView", false),
            field("chamber", "ChamberFacts", false),
            field("detector", "DetectorHealth", false),
            field("heat_warnings", "array:ChamberHeatCause", false),
            field("heatbreak", "HeatbreakFacts", false),
            field("held_settings", "array:HeldSetting", false),
            field("interventions", "array:Intervention", true),
            field("job", "JobSnapshot", false),
            field("last_resume", "LastResume", false),
            field("latest_image", "ImageRef", false),
            field("manifest", "JobManifest", false),
            field("print", "PrintRecord", true),
            field("printer", "PrinterSnapshot", false),
            field("printer_fans", "PrinterFans", false),
            field("printer_stop", "PrinterStop", false),
            field("recent_events", "array:EventRecord", true),
            field("slicer", "SlicerPlan", false),
        ]
    );
    assert_eq!(
        context.schema().get("title").and_then(Value::as_str),
        Some("PrintContext")
    );
}

/// A look carries exactly the fields the contract states, round-trips its
/// canonical values, and omits what it does not carry rather than writing
/// `null`.
#[test]
fn a_look_carries_exactly_the_stated_fields() {
    let look = look();
    assert_eq!(
        wire_fields(&look.schema()),
        vec![
            field("arrived", "array:EventRecord", false),
            field("detector_paused", "boolean", true),
            field("event", "EventRecord", true),
            field("frame", "ImageRef", false),
            field("image_fallback", "ImageFallback", false),
            field("image_kind", "ImageKind", false),
            field("image_note", "string", false),
            field("image_path", "string", false),
            field("job", "JobSnapshot", false),
            field("printer", "PrinterSnapshot", false),
        ]
    );
    for value in look.samples() {
        let round = look
            .round_trip(value.clone())
            .unwrap_or_else(|error| panic!("Look: {error}"));
        assert_eq!(round, value, "Look does not survive a round trip");
    }
    let minimal = look.minimal();
    let object = minimal.as_object().expect("an object");
    for name in [
        "arrived",
        "frame",
        "image_path",
        "image_note",
        "printer",
        "job",
    ] {
        assert!(
            !object.contains_key(name),
            "the minimal look carries {name}"
        );
    }
}

/// The print's context round-trips its canonical values unchanged, and an
/// optional it does not carry is absent from the serialized object rather
/// than `null`: a snapshot that could not be taken is one the agent is not
/// shown.
#[test]
fn the_print_context_round_trips_and_omits_what_it_does_not_carry() {
    let context = print_context();
    for value in context.samples() {
        let round = context
            .round_trip(value.clone())
            .unwrap_or_else(|error| panic!("PrintContext: {error}"));
        assert_eq!(round, value, "PrintContext does not survive a round trip");
    }
    let minimal = context.minimal();
    let object = minimal.as_object().expect("an object");
    for name in ["printer", "job", "manifest", "latest_image"] {
        assert!(
            !object.contains_key(name),
            "the minimal context carries {name} as {:?}",
            object.get(name)
        );
    }
    let nonsense = printobserver_types::serde_json::json!({ "print": "not a record" });
    assert!(context.round_trip(nonsense).is_err());
}

/// The event draft carries exactly the fields the contract states: the
/// envelope's own less the identifier and the image the store adds.
#[test]
fn the_event_draft_carries_exactly_the_stated_fields() {
    let expected = vec![
        field("kind", "EventKind", true),
        field("payload", "any", true),
        field("print_id", "PrintId", false),
        field("raw", "RawBytes", false),
        field("received_at", "Timestamp", true),
        field("source", "EventSource", true),
    ];
    assert_eq!(wire_fields(&schema_of::<EventDraft>()), expected);
}

/// The history query carries exactly the fields the contract states.
#[test]
fn the_history_query_carries_exactly_the_stated_fields() {
    let expected = vec![
        field("kinds", "array:EventKind", true),
        field("limit", "integer", false),
        field("print_id", "PrintId", true),
        field("since", "Timestamp", false),
        field("until", "Timestamp", false),
    ];
    assert_eq!(wire_fields(&schema_of::<HistoryQuery>()), expected);
}

/// The detector's status is five states on the wire, as the status and
/// context reads answer it: `since` is `null` exactly when the status is
/// `unchecked`; a scoring status may name its failing health check beside it,
/// and any other may say why scoring is not read. Each state round-trips to
/// that object and back, an object the old three statuses wrote still reads,
/// and an object pairing them any other way is refused rather than read.
#[test]
fn the_detectors_health_round_trips_its_five_states_and_refuses_any_other() {
    use printobserver_types::serde_json::{self, json};
    let since = printobserver_types::Timestamp::sample_full();
    let at = serde_json::to_value(since).expect("an instant renders");
    for (health, wire) in [
        (
            DetectorHealth::Unchecked {
                scoring_unread: None,
            },
            json!({ "status": "unchecked", "since": null }),
        ),
        (
            DetectorHealth::Unchecked {
                scoring_unread: Some("no API".to_owned()),
            },
            json!({ "status": "unchecked", "since": null, "scoring_unread": "no API" }),
        ),
        (
            DetectorHealth::Available {
                since,
                scoring_unread: None,
            },
            json!({ "status": "available", "since": at }),
        ),
        (
            DetectorHealth::Unavailable {
                since,
                scoring_unread: Some("no printer".to_owned()),
            },
            json!({ "status": "unavailable", "since": at, "scoring_unread": "no printer" }),
        ),
        (
            DetectorHealth::Scoring {
                since,
                verdict: ScoringVerdict::NothingFlagged,
                probe_failure: None,
            },
            json!({ "status": "scoring_nothing_flagged", "since": at }),
        ),
        (
            DetectorHealth::Scoring {
                since,
                verdict: ScoringVerdict::Flagged,
                probe_failure: Some("answered 503".to_owned()),
            },
            json!({ "status": "scoring_flagged", "since": at, "probe_failure": "answered 503" }),
        ),
    ] {
        assert_eq!(
            serde_json::to_value(health.clone()).expect("it renders"),
            wire
        );
        let read: DetectorHealth = serde_json::from_value(wire).expect("it reads back");
        assert_eq!(read, health);
    }
    for refused in [
        json!({ "status": "unchecked", "since": at }),
        json!({ "status": "available", "since": null }),
        json!({ "status": "unavailable" }),
        json!({ "status": "unchecked" }),
        json!({ "status": "scoring_flagged", "since": null }),
        json!({ "status": "available", "since": at, "probe_failure": "answered 503" }),
        json!({ "status": "scoring_nothing_flagged", "since": at, "scoring_unread": "x" }),
    ] {
        assert!(
            serde_json::from_value::<DetectorHealth>(refused.clone()).is_err(),
            "{refused} was read"
        );
    }
}
