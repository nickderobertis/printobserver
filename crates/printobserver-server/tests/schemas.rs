//! The checked-in API description is what this server declares, and nothing else.
//!
//! # Why this server checks a description in beside the contracts' schemas
//!
//! The three clients are generated rather than written, and a generator needs
//! two things: the shapes, which the declaring crates already check in, and
//! **which operations there are, what each takes and what each answers**, which
//! until now existed only as [`OPERATIONS`] inside this crate. A generator that
//! read that array would have to link this crate, and a client that linked this
//! crate would be a second copy of the server. So the array is written out,
//! under `schemas/printobserver-server/`, by the same generate-or-refuse
//! mechanism the contracts use: run with `PRINTOBSERVER_SCHEMAS=write` this
//! writes the description, and run without it refuses a tree whose checked-in
//! description no longer matches what this server serves.
//!
//! # Every answer shape is written out beside it
//!
//! One file per shape a route can answer, generated through
//! [`schema_of`](printobserver_types::contract::schema_of) — the contracts'
//! own generator settings — so that a `$defs` entry here is byte-for-byte the
//! type file the declaring crate's `schemas/<crate>/` carries for it. That is
//! what lets the client generator resolve a reference to the contracts' own
//! file rather than to a second copy of it.
//!
//! # And the event kinds this crate declares
//!
//! The startup reconciliation is written down by this crate's own `reconcile`
//! module and nothing else, and the records of what it judged of a print's
//! camera frames by its own `judgements` module, so their payloads' schemas —
//! each marked with its kind through [`event_schema_of`] — are written here
//! beside the answer shapes.

#[path = "support/schema_files.rs"]
mod schema_files;

use printobserver_server::{
    Answer, CAMERA_VIEW_JUDGED_SCHEMA_VERSION, CameraViewJudgedPayload, CameraViewRefitPayload,
    CheckImageChangedPayload, Effect, FirstLayerAlignmentJudgedPayload, OPERATIONS, Operation,
    StartupOutcome, StartupReconciliationPayload, VERSION_PREFIX,
};
use printobserver_types::contract::{Sample as _, schema_of};
use printobserver_types::serde_json::{Value, json};
use printobserver_types::{EVENT_KIND_MARKER, EventBody, EventPayload, event_schema_of};
use schema_files::reconcile;

/// The file the operation list is written under.
const OPERATIONS_FILE: &str = "operations.json";

/// The version this description's own shape is at.
///
/// It is the description's shape rather than the API's: a consumer that reads
/// this file needs to know whether it still knows how to read it.
///
/// Version 2 gave every parameter `repeated`: whether a request may carry it
/// more than once, each a value of its own — which a query list is, sent as
/// one `name=value` per item. A version-1 reader would take that list as one
/// value, so the version moved with the shape rather than leaving a reader to
/// guess from an array it was never told about.
const DESCRIPTION_VERSION: u64 = 2;

/// The name of the shape one answer of one operation carries.
///
/// Read off the schema's own title rather than restated, so a renamed answer
/// type cannot leave a description naming the old one.
fn answer_type(operation: &Operation, answer: Answer) -> String {
    operation.response_schema(answer)["title"]
        .as_str()
        .unwrap_or_else(|| panic!("`{}`'s {answer} answer is a titled shape", operation.name))
        .to_owned()
}

/// One operation, as a consumer outside this crate reads it.
fn described(operation: &Operation) -> Value {
    let parameters: Vec<Value> = operation
        .request_shapes()
        .into_iter()
        .map(|(parameter, shape)| {
            json!({
                "name": parameter.name,
                "required": parameter.required,
                "located": format!("{:?}", parameter.located).to_lowercase(),
                "kind": format!("{:?}", parameter.kind).to_lowercase(),
                "repeated": parameter.repeated,
                "shape": shape,
            })
        })
        .collect();
    let answers: Vec<Value> = operation
        .answers_with()
        .iter()
        .map(|answer| json!({ "answer": answer.as_str(), "type": answer_type(operation, *answer) }))
        .collect();
    json!({
        "name": operation.name,
        "method": operation.method.as_str(),
        "path": operation.full_path(),
        "effect": match operation.effect {
            Effect::Read => "read".to_owned(),
            Effect::Write => "write".to_owned(),
            // A spool command is an action of the same vocabulary of kinds, and
            // is described as one: it carries a reason and an actor, and is
            // answered with its rejection.
            Effect::Command(command) => format!(
                "mutating:{}",
                printobserver_types::serde_json::to_value(command.action_kind())
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .expect("a spool command renders as the tag it is spelled by")
            ),
            Effect::Mutating(kind) => format!(
                "mutating:{}",
                printobserver_types::serde_json::to_value(kind)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .expect("an action renders as the tag it is spelled by")
            ),
            // A recovery action carries a reason and an actor and is answered
            // with its rejection too, so it is described as one.
            Effect::Recovery(kind) => format!("mutating:{kind}"),
        },
        "accepts": operation.accepts,
        "answers": operation.answers,
        "image_path_field": operation.image_path_field,
        "parameters": parameters,
        "responses": answers,
    })
}

/// The whole API description, as one document.
fn operations_document() -> Value {
    json!({
        "description_version": DESCRIPTION_VERSION,
        "version_prefix": VERSION_PREFIX,
        "media_type": printobserver_server::MEDIA_TYPE,
        "operations": OPERATIONS.iter().map(described).collect::<Vec<_>>(),
    })
}

/// Every answer shape any route can produce, by the file it is written under.
///
/// [`printobserver_server::ErrorAnswer`] is here although no operation declares
/// it: it is what this server answers a request it will not act on at all, and
/// a client that could not read one would report a transport failure where the
/// server had said in words what was wrong.
fn answer_schemas() -> Vec<(String, Value)> {
    vec![
        (
            "ActionAnswer.json".to_owned(),
            schema_of::<printobserver_server::ActionAnswer>(),
        ),
        (
            "CameraCheck.json".to_owned(),
            schema_of::<printobserver_server::CameraCheck>(),
        ),
        (
            "ContextAnswer.json".to_owned(),
            schema_of::<printobserver_server::ContextAnswer>(),
        ),
        (
            "ErrorAnswer.json".to_owned(),
            schema_of::<printobserver_server::ErrorAnswer>(),
        ),
        (
            "EventsAnswer.json".to_owned(),
            schema_of::<printobserver_server::EventsAnswer>(),
        ),
        (
            "PrintEnded.json".to_owned(),
            schema_of::<printobserver_server::PrintEnded>(),
        ),
        (
            "HistoryAnswer.json".to_owned(),
            schema_of::<printobserver_server::HistoryAnswer>(),
        ),
        (
            "ImageAnswer.json".to_owned(),
            schema_of::<printobserver_server::ImageAnswer>(),
        ),
        (
            "ManifestAnswer.json".to_owned(),
            schema_of::<printobserver_server::ManifestAnswer>(),
        ),
        (
            "PrintsAnswer.json".to_owned(),
            schema_of::<printobserver_server::PrintsAnswer>(),
        ),
        (
            "StatusAnswer.json".to_owned(),
            schema_of::<printobserver_server::StatusAnswer>(),
        ),
        (
            "PreflightAnswer.json".to_owned(),
            schema_of::<printobserver_server::PreflightAnswer>(),
        ),
        (
            "SpoolAnswer.json".to_owned(),
            schema_of::<printobserver_server::SpoolAnswer>(),
        ),
        (
            "SpoolCommandAnswer.json".to_owned(),
            schema_of::<printobserver_server::SpoolCommandAnswer>(),
        ),
        (
            "RecoveryAnswer.json".to_owned(),
            schema_of::<printobserver_server::RecoveryAnswer>(),
        ),
        (
            "BedClearAnswer.json".to_owned(),
            schema_of::<printobserver_server::BedClearAnswer>(),
        ),
        (
            "RecheckCameraAnswer.json".to_owned(),
            schema_of::<printobserver_server::RecheckCameraAnswer>(),
        ),
        (
            "DetectorReadiness.json".to_owned(),
            schema_of::<printobserver_server::DetectorReadiness>(),
        ),
        (
            "DetectorPrinterSource.json".to_owned(),
            schema_of::<printobserver_server::DetectorPrinterSource>(),
        ),
        (
            "HarnessReadiness.json".to_owned(),
            schema_of::<printobserver_server::HarnessReadiness>(),
        ),
        (
            "HarnessSignedIn.json".to_owned(),
            schema_of::<printobserver_server::HarnessSignedIn>(),
        ),
        (
            "HarnessTurn.json".to_owned(),
            schema_of::<printobserver_server::HarnessTurn>(),
        ),
        (
            "LastCheckImage.json".to_owned(),
            schema_of::<printobserver_server::LastCheckImage>(),
        ),
        (
            "SpoolsAnswer.json".to_owned(),
            schema_of::<printobserver_server::SpoolsAnswer>(),
        ),
        (
            "TimelineAnswer.json".to_owned(),
            schema_of::<printobserver_server::TimelineAnswer>(),
        ),
    ]
}

/// The event kinds this crate declares, and the vocabulary they carry.
fn event_schemas() -> Vec<(String, Value)> {
    vec![
        (
            "StartupReconciliationPayload.json".to_owned(),
            event_schema_of::<StartupReconciliationPayload>(),
        ),
        (
            "StartupOutcome.json".to_owned(),
            schema_of::<StartupOutcome>(),
        ),
        (
            "FirstLayerAlignmentJudgedPayload.json".to_owned(),
            event_schema_of::<FirstLayerAlignmentJudgedPayload>(),
        ),
        (
            "AlignmentJudgedVerdict.json".to_owned(),
            schema_of::<printobserver_server::AlignmentJudgedVerdict>(),
        ),
        (
            "CameraViewJudgedPayload.json".to_owned(),
            event_schema_of::<CameraViewJudgedPayload>(),
        ),
        (
            "JudgedLandmark.json".to_owned(),
            schema_of::<printobserver_server::JudgedLandmark>(),
        ),
        (
            "CameraViewRefitPayload.json".to_owned(),
            event_schema_of::<CameraViewRefitPayload>(),
        ),
        (
            "CheckImageChangedPayload.json".to_owned(),
            event_schema_of::<CheckImageChangedPayload>(),
        ),
        (
            "CameraCheckedPayload.json".to_owned(),
            event_schema_of::<printobserver_server::CameraCheckedPayload>(),
        ),
        (
            "UnavailableReason.json".to_owned(),
            schema_of::<printobserver_server::UnavailableReason>(),
        ),
    ]
}

/// Every judgement record this crate writes reads back as itself under its
/// own kind, with every field the contract states written out — a value
/// nobody knows as null — and none beside them.
#[test]
fn every_judgement_record_round_trips_under_its_kind() {
    fn round_trip<P>(kind: &str, fields: &[&str])
    where
        P: EventPayload
            + printobserver_types::contract::Sample
            + PartialEq
            + core::fmt::Debug
            + printobserver_types::serde::Serialize
            + printobserver_types::serde::de::DeserializeOwned,
    {
        round_trip_omitting::<P>(kind, fields, &[]);
    }
    /// As [`round_trip`], `omitted` written by the full sample alone: the
    /// optional fields a payload leaves out when they are empty, so a reader
    /// of a payload written before them reads it unchanged.
    fn round_trip_omitting<P>(kind: &str, fields: &[&str], omitted: &[&str])
    where
        P: EventPayload
            + printobserver_types::contract::Sample
            + PartialEq
            + core::fmt::Debug
            + printobserver_types::serde::Serialize
            + printobserver_types::serde::de::DeserializeOwned,
    {
        assert_eq!(P::KIND, kind);
        let mut samples = vec![P::sample_full(), P::sample_minimal()];
        samples.extend(P::sample_alternates());
        for (at, sample) in samples.into_iter().enumerate() {
            let body = EventBody::of(&sample).expect("it renders");
            let written = body.payload.as_object().expect("an object").clone();
            let mut names: Vec<&str> = written.keys().map(String::as_str).collect();
            names.sort_unstable();
            let mut expected = fields.to_vec();
            if at == 0 {
                expected.extend_from_slice(omitted);
            }
            expected.sort_unstable();
            assert_eq!(names, expected, "{kind} writes exactly its stated fields");
            let read: P = body.read::<P>().expect("its kind").expect("it reads back");
            assert_eq!(read, sample, "{kind}");
        }
    }
    round_trip::<FirstLayerAlignmentJudgedPayload>(
        "first_layer_alignment_judged",
        &[
            "verdict",
            "offset_px",
            "correction_px",
            "match_strength",
            "reason",
            "frame_sha256",
            "view_correction",
        ],
    );
    round_trip_omitting::<CameraViewJudgedPayload>(
        "camera_view_judged",
        &[
            "schema_version",
            "frame_sha256",
            "outcome",
            "view_correction",
            "reason",
        ],
        &["landmarks", "residual_px"],
    );
    round_trip::<CameraViewRefitPayload>("camera_view_refit", &["frame_sha256", "view_correction"]);
    round_trip::<CheckImageChangedPayload>(
        "check_image_changed",
        &["kind", "fallback", "frame_sha256"],
    );
    round_trip::<printobserver_server::CameraCheckedPayload>("camera_checked", &["camera_check"]);
}

/// Every `camera_view_judged` record this server writes states the version
/// that carries `landmarks` and `residual_px`, and the generated schema pins
/// the versions a reader may meet to the ones this server knows.
#[test]
fn a_camera_view_judgement_is_written_at_the_version_carrying_its_measurements() {
    assert_eq!(CAMERA_VIEW_JUDGED_SCHEMA_VERSION, 2);
    for sample in [
        CameraViewJudgedPayload::sample_full(),
        CameraViewJudgedPayload::sample_minimal(),
    ] {
        let body = EventBody::of(&sample).expect("it renders");
        assert_eq!(
            body.payload["schema_version"],
            json!(2),
            "{:#}",
            body.payload
        );
    }
    let schema = event_schema_of::<CameraViewJudgedPayload>();
    let version = &schema["properties"]["schema_version"];
    assert_eq!(version["minimum"], json!(1), "{schema:#}");
    assert_eq!(
        version["maximum"],
        json!(CAMERA_VIEW_JUDGED_SCHEMA_VERSION),
        "{schema:#}"
    );
    let required = schema["required"].as_array().expect("required fields");
    assert!(
        !required.contains(&json!("schema_version")),
        "a record stating no version still validates: {schema:#}"
    );
}

/// A `camera_view_judged` record an earlier release wrote — the 2026-11-29
/// print's own shape, stating no version and carrying no measurement — reads
/// as version 1, its measurements absent rather than invented.
#[test]
fn an_earlier_release_s_camera_view_judgement_reads_as_version_one() {
    let read: CameraViewJudgedPayload = EventBody {
        kind: CameraViewJudgedPayload::kind(),
        payload: json!({
            "frame_sha256": "b01119f6990df55a35c8f020912fdfde459b5400fc3c1c3454b653cd1ef548a0",
            "outcome": "unshifted",
            "view_correction": null,
            "reason": null,
        }),
    }
    .read::<CameraViewJudgedPayload>()
    .expect("its kind")
    .expect("an earlier release's record reads");
    assert_eq!(read.schema_version, 1);
    assert!(read.landmarks.is_empty());
    assert_eq!(read.residual_px, None);
    let rewritten = EventBody::of(&read).expect("it renders");
    assert_eq!(rewritten.payload["schema_version"], json!(1));
    assert!(rewritten.payload.get("landmarks").is_none());
    assert!(rewritten.payload.get("residual_px").is_none());
}

/// A `camera_view_judged` record at a version this server does not know — a
/// later release's, or none at all — is refused naming its version, rather
/// than read with whatever that version added silently dropped.
#[test]
fn a_camera_view_judgement_at_an_unknown_version_is_refused() {
    for version in [0, CAMERA_VIEW_JUDGED_SCHEMA_VERSION + 1] {
        let mut payload = EventBody::of(&CameraViewJudgedPayload::sample_minimal())
            .expect("it renders")
            .payload;
        payload["schema_version"] = json!(version);
        let refused = EventBody {
            kind: CameraViewJudgedPayload::kind(),
            payload,
        }
        .read::<CameraViewJudgedPayload>()
        .expect("its kind")
        .expect_err("an unknown version is refused");
        assert!(
            refused
                .to_string()
                .contains(&format!("schema_version is {version}")),
            "{refused}"
        );
    }
}

/// A verdict file an earlier release wrote — passed with no correction, or
/// failed on its offset — still reads: the pass as corrected by nothing.
#[test]
fn an_earlier_release_s_passed_verdict_reads_with_no_correction() {
    use printobserver_server::PrintAlignment;
    let read: PrintAlignment = printobserver_types::serde_json::from_value(
        json!({ "verdict": "passed", "offset_px": 14.5 }),
    )
    .expect("an earlier release's pass reads");
    assert_eq!(
        read,
        PrintAlignment::Passed {
            offset_px: 14.5,
            correction_px: [0.0, 0.0]
        }
    );
}

/// What this crate keeps under its state directory that another reads: each
/// print's first-layer alignment verdict, which the real-print suite records
/// and a recheck of the camera answers, and the failure it can carry.
fn state_schemas() -> Vec<(String, Value)> {
    vec![
        (
            "PrintAlignment.json".to_owned(),
            schema_of::<printobserver_server::PrintAlignment>(),
        ),
        (
            "AlignmentFailure.json".to_owned(),
            schema_of::<printobserver_server::AlignmentFailure>(),
        ),
    ]
}

/// Every alignment verdict the server keeps reads back as itself.
#[test]
fn every_alignment_verdict_round_trips() {
    use printobserver_server::PrintAlignment;
    let mut verdicts = vec![
        PrintAlignment::sample_full(),
        PrintAlignment::sample_minimal(),
    ];
    verdicts.extend(PrintAlignment::sample_alternates());
    for verdict in verdicts {
        let written = printobserver_types::serde_json::to_value(&verdict).expect("it serializes");
        let read: PrintAlignment =
            printobserver_types::serde_json::from_value(written.clone()).expect("it reads back");
        assert_eq!(read, verdict, "{written}");
    }
}

/// The image a print's last check was shown, as the status answers it, reads
/// back as itself: the whole frame with the reason it was shown, and the
/// three-panel image, whose reason is an explicit null rather than absent.
#[test]
fn every_last_check_image_round_trips() {
    use printobserver_server::LastCheckImage;
    for image in [
        LastCheckImage::sample_full(),
        LastCheckImage::sample_minimal(),
    ] {
        let written = printobserver_types::serde_json::to_value(&image).expect("it serializes");
        let read: LastCheckImage =
            printobserver_types::serde_json::from_value(written.clone()).expect("it reads back");
        assert_eq!(read, image, "{written}");
    }
    let three_panel = printobserver_types::serde_json::to_value(LastCheckImage::sample_minimal())
        .expect("it serializes");
    assert_eq!(three_panel["kind"], json!("three_panel"), "{three_panel}");
    assert_eq!(
        three_panel.get("fallback"),
        Some(&Value::Null),
        "the three-panel image says its fallback is null rather than leaving it out: {three_panel}"
    );
    assert!(
        LastCheckImage::sample_full().fallback.is_some(),
        "the whole frame is shown for a reason"
    );
}

/// Everything this crate writes into its own schema directory.
fn generated() -> Vec<(String, Value)> {
    let mut entries = answer_schemas();
    entries.extend(event_schemas());
    entries.extend(state_schemas());
    entries.push((OPERATIONS_FILE.to_owned(), operations_document()));
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    entries
}

/// The checked-in API description is what this server declares.
#[test]
fn the_checked_in_api_description_is_what_this_server_declares() {
    let findings = reconcile("printobserver-server", &generated());
    assert!(
        findings.is_empty(),
        "the checked-in API description has drifted:\n{}",
        findings.join("\n")
    );
}

/// The description names every operation this server serves, and no other.
#[test]
fn the_description_names_every_operation_and_no_other() {
    let document = operations_document();
    let described: Vec<String> = document["operations"]
        .as_array()
        .expect("the description carries an operation list")
        .iter()
        .map(|entry| {
            entry["name"]
                .as_str()
                .expect("a named operation")
                .to_owned()
        })
        .collect();

    let served: Vec<String> = OPERATIONS
        .iter()
        .map(|operation| operation.name.to_owned())
        .collect();
    assert_eq!(described, served);
}

/// Every value a request carries is described with a shape a consumer can type.
///
/// A generated client needs the contracts' own type where the value is one of
/// theirs, and a scalar shape where it is not. A description that said only
/// `structured` would leave a generator typing a manifest as anything.
#[test]
fn every_value_a_request_carries_is_described_with_a_shape() {
    let mut named_types = 0_usize;
    for operation in &OPERATIONS {
        for (parameter, shape) in operation.request_shapes() {
            let referenced = shape.get("$ref").and_then(Value::as_str);
            // A value that may be absent is declared as its own type or null,
            // which is a list of names rather than a name.
            let scalar = shape.get("type").is_some_and(Value::is_string)
                || shape
                    .get("type")
                    .and_then(Value::as_array)
                    .is_some_and(|names| names.iter().any(Value::is_string));
            assert!(
                referenced.is_some() || scalar,
                "`{}` describes `{}` as {shape}, which is neither one of the contracts' \
                 own types nor a scalar",
                operation.name,
                parameter.name
            );
            if let Some(reference) = referenced {
                named_types += 1;
                let name = reference
                    .strip_prefix("#/$defs/")
                    .expect("a reference names one of the contracts' own types");
                assert!(
                    schema_files::checked_in(name),
                    "`{}` describes `{}` as `{name}`, which the contracts check in no \
                     schema for",
                    operation.name,
                    parameter.name
                );
            }
        }
    }
    assert!(
        named_types > 0,
        "no request value is described by one of the contracts' own types, so this \
         walk is over shapes nothing types"
    );
}

/// Every described operation carries the values its own request declares.
#[test]
fn every_described_operation_carries_the_values_its_request_declares() {
    for operation in &OPERATIONS {
        let entry = described(operation);
        let names: Vec<String> = entry["parameters"]
            .as_array()
            .expect("a described operation carries its parameters")
            .iter()
            .map(|parameter| {
                parameter["name"]
                    .as_str()
                    .expect("a named value")
                    .to_owned()
            })
            .collect();
        let declared: Vec<String> = operation
            .request()
            .into_iter()
            .map(|parameter| parameter.name)
            .collect();
        assert_eq!(names, declared, "`{}`", operation.name);
    }
}

/// The description is at the version whose shape carries `repeated`, and a
/// value is described as repeated exactly when its operation declares it so —
/// a query value, described as a list of its kind — and as nothing else.
#[test]
fn a_repeated_value_is_described_as_one_at_the_description_version_that_carries_it() {
    let document = operations_document();
    assert_eq!(document["description_version"], json!(2));

    let mut repeated = Vec::new();
    for operation in &OPERATIONS {
        let entry = described(operation);
        let declared = operation.request();
        let parameters = entry["parameters"]
            .as_array()
            .expect("a described operation carries its parameters");
        for (parameter, described) in declared.iter().zip(parameters) {
            assert_eq!(
                described["repeated"],
                json!(parameter.repeated),
                "`{}`'s `{}`",
                operation.name,
                parameter.name
            );
            if parameter.repeated {
                assert_eq!(described["located"], json!("query"), "{described}");
                assert_eq!(described["shape"]["type"], json!("array"), "{described}");
                repeated.push(format!("{}.{}", operation.name, parameter.name));
            }
        }
    }
    assert_eq!(
        repeated,
        vec![
            "events.kinds".to_owned(),
            "events.exclude_kinds".to_owned(),
            "printer_history.kinds".to_owned(),
        ]
    );
}

/// A mutating operation is described as answering the policy's own rejection.
///
/// The rejection is an answer rather than a transport failure, and a client
/// generated from a description that did not say so would report one as the
/// other.
#[test]
fn every_mutating_operation_is_described_as_answering_a_rejection() {
    for operation in &OPERATIONS {
        let entry = described(operation);
        let answers: Vec<String> = entry["responses"]
            .as_array()
            .expect("a described operation carries its answers")
            .iter()
            .map(|answer| {
                answer["answer"]
                    .as_str()
                    .expect("a named answer")
                    .to_owned()
            })
            .collect();
        match operation.effect {
            Effect::Mutating(_) | Effect::Command(_) | Effect::Recovery(_) => assert_eq!(
                answers,
                vec!["success".to_owned(), "rejected".to_owned()],
                "`{}`",
                operation.name
            ),
            Effect::Read | Effect::Write => {
                assert_eq!(answers, vec!["success".to_owned()], "`{}`", operation.name);
            }
        }
    }
}

/// The startup kind is written under its own name, marked with it, and reads
/// back under that name in each of the three outcomes it can carry.
#[test]
fn the_startup_kind_is_written_under_its_own_name_and_reads_back_under_it() {
    assert_eq!(StartupReconciliationPayload::KIND, "startup_reconciliation");
    assert_eq!(
        event_schema_of::<StartupReconciliationPayload>()[EVENT_KIND_MARKER],
        "startup_reconciliation"
    );
    let mut outcomes = vec![StartupOutcome::sample_full()];
    outcomes.extend(StartupOutcome::sample_alternates());
    assert_eq!(outcomes.len(), 3, "the three outcomes a restart records");
    for outcome in outcomes {
        let written = StartupReconciliationPayload {
            print_id: printobserver_types::PrintId::sample_full(),
            outcome,
        };
        let body = EventBody::of(&written).expect("a payload renders");
        assert_eq!(body.kind.as_str(), "startup_reconciliation");
        assert_eq!(
            body.read::<StartupReconciliationPayload>()
                .expect("under its own kind")
                .expect("of its own type"),
            written
        );
    }
}

/// An answer renders as the name the description spells it by, so a message
/// naming one says what a consumer reading the description reads.
#[test]
fn an_answer_renders_as_the_name_the_description_spells() {
    for (answer, spelled) in [(Answer::Success, "success"), (Answer::Rejected, "rejected")] {
        assert_eq!(answer.as_str(), spelled);
        assert_eq!(answer.to_string(), spelled);
    }
}
