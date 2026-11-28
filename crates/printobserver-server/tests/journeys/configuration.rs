//! Every field the configuration declares, and the refusal it produces.
//!
//! The walk here is over [`ConfigField::ALL`] rather than over a sample: for
//! each field in turn it starts **the real server** — `Server::start`, the
//! composition root the installed unit's own command reaches — against a
//! configuration in which that one field is unacceptable, and asserts the
//! refusal names that field.
//!
//! The unacceptable value is one of the field's own kind. A required field is
//! left out; a range is inverted so it admits nothing; the address the machine
//! is at is one nothing answers at; a path is one that cannot be created or
//! read; a vocabulary value is one outside the vocabulary; the answer bound is
//! one at the producer's own timeout. A field whose unacceptable value were
//! merely "not a number" would prove the parser rather than the validation.
//!
//! Two things keep the walk from falling behind the type. It matches on
//! [`ConfigField`], so a variant added and not handled will not compile; and
//! [`the_declared_fields_are_exactly_what_the_configuration_type_carries`]
//! reads the configuration type's own schema and refuses a field the type
//! declares and the walk does not — and refuses a declaration carrying fewer
//! than the fields this program is required to take.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::PathBuf;

use printobserver_server::{ConfigField, ConfigFile, Server};
use printobserver_types::serde_json::Value;
use tempfile::TempDir;

use crate::probes::{base_url, silent_host, unreachable_address};
use crate::world::{document, remove, set, write};

/// The fields this program is required to take, whatever else it declares.
///
/// Named here rather than read off the type, because a walk over a type this
/// crate writes could otherwise be satisfied by declaring almost nothing.
const REQUIRED_FIELDS: [&str; 9] = [
    "state_dir",
    "octoprint.url",
    "octoprint.api_key",
    "safety",
    "supervisor.harness",
    "supervisor.skill_path",
    "listen",
    "ingress.answer_bound_ms",
    "ingress.shared_secret",
];

/// A path that is not a file this program can read.
fn unreadable(root: &std::path::Path) -> PathBuf {
    root.join("nothing-is-here.md")
}

/// A path that cannot be created: this one names a directory under a file,
/// which no `mkdir -p` can make.
fn uncreatable(root: &std::path::Path) -> PathBuf {
    let occupied = root.join("occupied");
    std::fs::write(&occupied, b"not a directory").expect("a file is writable");
    occupied.join("state")
}

/// One configuration in which exactly `field` is unacceptable.
///
/// Answers the document, and the path of anything it had to put on disk first.
fn unacceptable(
    field: ConfigField,
    root: &std::path::Path,
    reachable: &str,
    unreachable: SocketAddr,
) -> toml::Value {
    let mut document = document(root, reachable);
    match field {
        ConfigField::StateDir => set(
            &mut document,
            "state_dir",
            toml::Value::String(uncreatable(root).display().to_string()),
        ),
        ConfigField::Listen => set(
            &mut document,
            "listen",
            toml::Value::String("this is not an address".to_owned()),
        ),
        // An address nothing answers at, which only the machine can rule on.
        ConfigField::OctoprintUrl => set(
            &mut document,
            "octoprint.url",
            toml::Value::String(format!("http://{unreachable}")),
        ),
        ConfigField::OctoprintApiKey => remove(&mut document, "octoprint.api_key"),
        ConfigField::OctoprintFan => set(
            &mut document,
            "octoprint.fan",
            toml::Value::String("maybe".to_owned()),
        ),
        // A range whose minimum is above its maximum admits no value at all.
        ConfigField::SafetyEnvelope => {
            let mut inverted = toml::Table::new();
            inverted.insert("min".to_owned(), toml::Value::Float(1.5));
            inverted.insert("max".to_owned(), toml::Value::Float(0.5));
            set(
                &mut document,
                "safety.allowed.feedrate",
                toml::Value::Table(inverted),
            );
        }
        ConfigField::Harness => remove(&mut document, "supervisor.harness"),
        ConfigField::Model => set(&mut document, "supervisor.model", toml::Value::from("")),
        ConfigField::SkillPath => set(
            &mut document,
            "supervisor.skill_path",
            toml::Value::String(unreadable(root).display().to_string()),
        ),
        ConfigField::PromptTemplatePath => set(
            &mut document,
            "supervisor.prompt_template_path",
            toml::Value::String(unreadable(root).display().to_string()),
        ),
        ConfigField::ObservationIntervalS
        | ConfigField::AutoCompactTokens
        | ConfigField::IdleCompactTokens
        | ConfigField::CheckTurnTimeoutS => unacceptable_count(field, &mut document),
        ConfigField::ObicoUrl
        | ConfigField::ObicoAccessToken
        | ConfigField::PrinterPollS
        | ConfigField::UnattendedWindowS
        | ConfigField::ObicoMlApiUrl
        | ConfigField::ObicoPrinterId
        | ConfigField::VisionBlankFrameMaxStddev => unacceptable_watch(field, &mut document),
        ConfigField::IngressAnswerBoundMs => set(
            &mut document,
            "ingress.answer_bound_ms",
            toml::Value::Integer(
                i64::try_from(printobserver_server::OBICO_POSTING_TIMEOUT_MS)
                    .expect("the recorded timeout is a number"),
            ),
        ),
        ConfigField::IngressSharedSecret => remove(&mut document, "ingress.shared_secret"),
        // Optional, so what makes it unacceptable is a value no caller could
        // present rather than its absence.
        ConfigField::ApiCredential => {
            let mut api = toml::Table::new();
            api.insert(
                "credential".to_owned(),
                toml::Value::String("   ".to_owned()),
            );
            set(&mut document, "api", toml::Value::Table(api));
        }
        // Optional, and a digest in any other spelling is not one: here an
        // uppercase one, which `printobserver credential issue` never prints.
        ConfigField::ApiCredentialVerifier => set(
            &mut document,
            "api.credential_verifier",
            toml::Value::String(crate::world::operator_verifier().to_uppercase()),
        ),
        // Optional too: an address that is not a web address at all.
        ConfigField::CameraSnapshotUrl => set(
            &mut document,
            "camera",
            toml::Value::Table(toml::Table::from_iter([(
                "snapshot_url".to_owned(),
                toml::Value::String("file:///var/lib/camera/frame.jpg".to_owned()),
            )])),
        ),
        ConfigField::CameraCalibration => unacceptable_calibration(root, &mut document),
        ConfigField::SpoolsPreflight
        | ConfigField::SpoolsBufferPercent
        | ConfigField::SpoolsBufferMinG
        | ConfigField::SpoolsAnalysisWaitSeconds => unacceptable_spools(field, &mut document),
        ConfigField::SheetsAllowed => unacceptable_sheets(&mut document),
        // The `[recovery]` keys and the `[policy.recovery]` ones.
        recovery if recovery.key().starts_with("recovery.") => {
            unacceptable_recovery(recovery, &mut document);
        }
        grants => unacceptable_grants(grants, &mut document),
    }
    document
}

/// The supervisor's counts, each made unacceptable: an interval of nothing,
/// which would observe a print without pause; a compaction at a conversation
/// of no tokens, which every turn has already passed; one at a size below
/// nothing; and a harness check whose turn may take no time at all.
fn unacceptable_count(field: ConfigField, document: &mut toml::Value) {
    let (key, count) = match field {
        ConfigField::ObservationIntervalS => ("supervisor.observation_interval_s", 0),
        ConfigField::AutoCompactTokens => ("supervisor.auto_compact_tokens", 0),
        // A check whose turn may take no time at all: every turn would have
        // timed out before it started.
        ConfigField::CheckTurnTimeoutS => ("supervisor.check_turn_timeout_s", 0),
        _ => ("supervisor.idle_compact_tokens", -150_000),
    };
    set(document, key, toml::Value::Integer(count));
}

/// `Obico`'s and the printer watch's fields, each made unacceptable: an
/// address with its token that is no web address and one missing its token, a
/// poll and a window outside the range each admits, a detector address that is
/// no web address, and a blank-frame bound below the one grey level it admits.
fn unacceptable_watch(field: ConfigField, document: &mut toml::Value) {
    match field {
        // Given with its token, as it must be, and not a web address.
        ConfigField::ObicoUrl => set(
            document,
            "obico",
            obico(Some("ftp://127.0.0.1:3334"), Some(OBICO_TOKEN)),
        ),
        // The address alone: the token it needs is missing.
        ConfigField::ObicoAccessToken => set(
            document,
            "obico",
            obico(Some("http://127.0.0.1:3334"), None),
        ),
        // A poll faster than the five seconds the watch admits.
        ConfigField::PrinterPollS => set(
            document,
            "supervisor.printer_poll_s",
            toml::Value::Integer(4),
        ),
        // A window longer than the day it admits.
        ConfigField::UnattendedWindowS => set(
            document,
            "supervisor.unattended_window_s",
            toml::Value::Integer(86_401),
        ),
        // Optional: an address that is not a web address at all.
        ConfigField::ObicoMlApiUrl => set(
            document,
            "obico",
            toml::Value::Table(toml::Table::from_iter([(
                "ml_api_url".to_owned(),
                toml::Value::String("ftp://127.0.0.1:3333".to_owned()),
            )])),
        ),
        // Optional: a number no printer of Obico's is.
        ConfigField::ObicoPrinterId => set(
            document,
            "obico",
            toml::Value::Table(toml::Table::from_iter([(
                "printer_id".to_owned(),
                toml::Value::Integer(0),
            )])),
        ),
        // A bound below the one grey level it admits.
        ConfigField::VisionBlankFrameMaxStddev => set(
            document,
            "vision",
            toml::Value::Table(toml::Table::from_iter([(
                "blank_frame_max_stddev".to_owned(),
                toml::Value::Float(0.5),
            )])),
        ),
        _ => unreachable!("{field} is not one of the watch's fields"),
    }
}

/// Make the camera calibration unacceptable: a file that is no calibration.
fn unacceptable_calibration(root: &std::path::Path, document: &mut toml::Value) {
    let path = root.join("calibration.json");
    std::fs::write(&path, "{\"schema_version\": 1}").expect("a file is written");
    set(
        document,
        "camera",
        toml::Value::Table(toml::Table::from_iter([(
            "calibration".to_owned(),
            toml::Value::String(path.display().to_string()),
        )])),
    );
}

/// Make the sheet table unacceptable: a material listed on no sheet, which
/// no start could ever satisfy.
fn unacceptable_sheets(document: &mut toml::Value) {
    set(
        document,
        "sheets",
        toml::Value::Table(toml::Table::from_iter([(
            "allowed".to_owned(),
            toml::Value::Table(toml::Table::from_iter([(
                "PLA".to_owned(),
                toml::Value::Array(Vec::new()),
            )])),
        )])),
    );
}

/// The `[spools]` key one field is, made unacceptable: a mode outside the
/// three, a negative margin, a negative wait.
fn unacceptable_spools(field: ConfigField, document: &mut toml::Value) {
    match field {
        // A mode outside the three a start can take.
        ConfigField::SpoolsPreflight => set(
            document,
            "spools",
            spools("preflight", toml::Value::String("sometimes".to_owned())),
        ),
        // A margin below nothing, which asks a spool for less than a print
        // needs.
        ConfigField::SpoolsBufferPercent => set(
            document,
            "spools",
            spools("buffer_percent", toml::Value::Float(-5.0)),
        ),
        ConfigField::SpoolsBufferMinG => set(
            document,
            "spools",
            spools("buffer_min_g", toml::Value::Float(-1.0)),
        ),
        // A wait that ended before it began.
        ConfigField::SpoolsAnalysisWaitSeconds => set(
            document,
            "spools",
            spools("analysis_wait_seconds", toml::Value::Integer(-30)),
        ),
        other => panic!("`{other}` is not a `[spools]` key"),
    }
}

/// A `[recovery]` table stating every fact of a machine this walk can drive.
fn recovery_facts() -> toml::Table {
    toml::from_str(
        "away_from_bed = \"z_plus\"\nmax_z_mm = 200.0\nmax_lift_mm = 50.0\n\
         clearance_margin_mm = 5.0\npark_xy = [10.0, 200.0]\nz_home_xy = [100.0, 100.0]\n\
         z_home_sweeps_bed = false\n",
    )
    .expect("the recovery facts are a table")
}

/// The `[recovery]` key one field is, made unacceptable: a direction that is
/// neither, a height of nothing, a lift past the machine, a margin below
/// nothing, a place with one figure, or a fact left out.
fn unacceptable_recovery(field: ConfigField, document: &mut toml::Value) {
    let mut facts = recovery_facts();
    match field {
        ConfigField::RecoveryAwayFromBed => {
            facts.insert("away_from_bed".to_owned(), toml::Value::from("sideways"));
        }
        ConfigField::RecoveryMaxZMm => {
            facts.insert("max_z_mm".to_owned(), toml::Value::Float(0.0));
        }
        ConfigField::RecoveryMaxLiftMm => {
            facts.insert("max_lift_mm".to_owned(), toml::Value::Float(500.0));
        }
        ConfigField::RecoveryClearanceMarginMm => {
            facts.insert("clearance_margin_mm".to_owned(), toml::Value::Float(-1.0));
        }
        ConfigField::RecoveryParkXy => {
            facts.insert(
                "park_xy".to_owned(),
                toml::Value::Array(vec![toml::Value::Float(10.0)]),
            );
        }
        ConfigField::RecoveryZHomeXy => {
            facts.insert(
                "z_home_xy".to_owned(),
                toml::Value::Array(vec![toml::Value::Float(-5.0), toml::Value::Float(5.0)]),
            );
        }
        ConfigField::RecoveryZHomeSweepsBed => {
            facts.remove("z_home_sweeps_bed");
        }
        other => panic!("`{other}` is not a `[recovery]` key"),
    }
    set(document, "recovery", toml::Value::Table(facts));
}

/// The `[policy.recovery]` key one field is, made unacceptable: an action
/// this program does not have, the Z home granted to the agent, or the
/// agent's word counted as clearance.
fn unacceptable_grants(field: ConfigField, document: &mut toml::Value) {
    let (key, value) = match field {
        ConfigField::PolicyRecoveryOperator => ("operator", "recover_everything"),
        ConfigField::PolicyRecoveryAgent => ("agent", "recover_home_z"),
        ConfigField::PolicyRecoveryAsserting => ("asserting", "agent"),
        other => panic!("`{other}` is not a `[policy.recovery]` key"),
    };
    let grants = toml::Table::from_iter([(
        key.to_owned(),
        toml::Value::Array(vec![toml::Value::from(value)]),
    )]);
    set(
        document,
        "policy",
        toml::Value::Table(toml::Table::from_iter([(
            "recovery".to_owned(),
            toml::Value::Table(grants),
        )])),
    );
}

/// A `[spools]` table carrying one key.
fn spools(key: &str, value: toml::Value) -> toml::Value {
    toml::Value::Table(toml::Table::from_iter([(key.to_owned(), value)]))
}

/// A token for `Obico`'s API no refusal may quote.
const OBICO_TOKEN: &str = "an-obico-token-no-refusal-may-quote";

/// An `[obico]` table carrying whichever of its two values are given.
fn obico(url: Option<&str>, access_token: Option<&str>) -> toml::Value {
    let mut table = toml::Table::new();
    if let Some(url) = url {
        table.insert("url".to_owned(), toml::Value::String(url.to_owned()));
    }
    if let Some(token) = access_token {
        table.insert(
            "access_token".to_owned(),
            toml::Value::String(token.to_owned()),
        );
    }
    toml::Value::Table(table)
}

/// Every field the configuration declares is refused by its own name.
#[tokio::test(flavor = "multi_thread")]
async fn every_declared_field_is_refused_naming_itself() {
    // One address that answers, so that the walk is about the field it is
    // about: a server refused for an unreachable machine would pass the
    // OctoPrint-address journey for the wrong reason on every other one.
    let reachable = silent_host().await;
    let base = base_url(&reachable);
    // And one no server can be listening on.
    let unreachable = unreachable_address();

    for field in ConfigField::ALL {
        let root = TempDir::new().expect("a journey's own root");
        let document = unacceptable(field, root.path(), &base, unreachable);
        let path = write(root.path(), &document);

        let refusal = Server::start(&path)
            .await
            .err()
            .unwrap_or_else(|| panic!("`{field}` was made unacceptable and the server started"));

        assert_eq!(
            refusal.field(),
            Some(field),
            "the refusal for `{field}` named {:?} instead: {refusal}",
            refusal.field()
        );
        assert!(
            refusal.to_string().contains(field.key()),
            "the refusal for `{field}` does not name it: {refusal}"
        );
        // The address is one the start asked and found nothing at, rather than
        // one it could not take.
        if field == ConfigField::OctoprintUrl {
            assert!(
                refusal.to_string().contains("nothing answers there"),
                "the start did not ask {unreachable} and find nothing: {refusal}"
            );
        }
    }
}

/// An `[obico]` table carrying a token and no address is refused naming the
/// address it lacks, and no refusal of that table quotes the token.
#[tokio::test(flavor = "multi_thread")]
async fn an_obico_token_without_an_address_is_refused_and_never_quoted() {
    let reachable = silent_host().await;
    let base = base_url(&reachable);
    for (table, field) in [
        (obico(None, Some(OBICO_TOKEN)), ConfigField::ObicoUrl),
        (
            obico(Some("not a url"), Some(OBICO_TOKEN)),
            ConfigField::ObicoUrl,
        ),
        (
            obico(Some("http://127.0.0.1:3334"), Some("   ")),
            ConfigField::ObicoAccessToken,
        ),
        (
            obico(Some("http://127.0.0.1:3334"), Some("two words")),
            ConfigField::ObicoAccessToken,
        ),
    ] {
        let root = TempDir::new().expect("a journey's own root");
        let mut document = document(root.path(), &base);
        set(&mut document, "obico", table);
        let path = write(root.path(), &document);
        let refusal = Server::start(&path)
            .await
            .err()
            .unwrap_or_else(|| panic!("an incomplete [obico] table was accepted"));
        assert_eq!(refusal.field(), Some(field), "{refusal}");
        for shown in [refusal.to_string(), format!("{refusal:?}")] {
            assert!(
                !shown.contains(OBICO_TOKEN),
                "a refusal quoted the token: {shown}"
            );
        }
    }
}

/// A camera or `Obico` address that only begins like a web address is refused
/// naming its own field, before the server starts.
#[tokio::test(flavor = "multi_thread")]
async fn an_address_that_is_not_a_web_address_is_refused_naming_its_field() {
    let reachable = silent_host().await;
    let base = base_url(&reachable);
    for written in [
        "http://?x",
        "http://[invalid",
        "http://",
        "ftp://127.0.0.1/frame.jpg",
    ] {
        for (table, field) in [
            (
                toml::Value::Table(toml::Table::from_iter([(
                    "snapshot_url".to_owned(),
                    toml::Value::String(written.to_owned()),
                )])),
                ConfigField::CameraSnapshotUrl,
            ),
            (
                obico(Some(written), Some(OBICO_TOKEN)),
                ConfigField::ObicoUrl,
            ),
        ] {
            let root = TempDir::new().expect("a journey's own root");
            let mut document = document(root.path(), &base);
            let section = if field == ConfigField::CameraSnapshotUrl {
                "camera"
            } else {
                "obico"
            };
            set(&mut document, section, table);
            let path = write(root.path(), &document);
            let refusal = Server::start(&path)
                .await
                .err()
                .unwrap_or_else(|| panic!("`{written}` was accepted as `{field}`"));
            assert_eq!(refusal.field(), Some(field), "{written}: {refusal}");
        }
    }
}

/// A configuration naming a camera and `Obico`'s API is accepted, and no debug
/// form of what it was read into shows the token.
#[tokio::test(flavor = "multi_thread")]
async fn a_camera_and_obicos_api_are_accepted_and_the_token_never_shown() {
    let reachable = silent_host().await;
    let root = TempDir::new().expect("a journey's own root");
    let mut document = document(root.path(), &base_url(&reachable));
    set(
        &mut document,
        "camera",
        toml::Value::Table(toml::Table::from_iter([(
            "snapshot_url".to_owned(),
            toml::Value::String("https://127.0.0.1:1984/api/frame.jpeg?src=camera".to_owned()),
        )])),
    );
    set(
        &mut document,
        "obico",
        obico(Some("http://127.0.0.1:3334"), Some(OBICO_TOKEN)),
    );
    let path = write(root.path(), &document);

    let read = printobserver_server::ServerConfig::load(&path).expect("the configuration reads");
    assert_eq!(
        read.camera_snapshot_url
            .as_ref()
            .map(printobserver_vision_api::WebAddress::as_str),
        Some("https://127.0.0.1:1984/api/frame.jpeg?src=camera")
    );
    let api = read.obico_api.as_ref().expect("Obico's API is configured");
    assert_eq!(api.url().as_str(), "http://127.0.0.1:3334");
    let parsed: ConfigFile = toml::from_str(&std::fs::read_to_string(&path).expect("readable"))
        .expect("the document parses");
    for shown in [
        format!("{read:?}"),
        format!("{api:?}"),
        format!("{parsed:?}"),
    ] {
        assert!(shown.contains("127.0.0.1:3334"), "{shown}");
        assert!(
            !shown.contains(OBICO_TOKEN),
            "a debug form showed the token: {shown}"
        );
    }

    let running = Server::start(&path)
        .await
        .expect("a camera and Obico's API start the composition root");
    running.stop().await;
}

/// The configuration this repository's own journeys ship is accepted, and its
/// server serves.
#[tokio::test(flavor = "multi_thread")]
async fn the_base_configuration_starts_a_server() {
    let reachable = silent_host().await;
    let root = TempDir::new().expect("a journey's own root");
    let path = write(root.path(), &document(root.path(), &base_url(&reachable)));

    let running = Server::start(&path)
        .await
        .expect("the base configuration starts the composition root");

    assert!(
        running.address().port() != 0,
        "the server did not take a port"
    );
    running.stop().await;
}

/// A file that is not this program's configuration is refused naming the file.
#[tokio::test(flavor = "multi_thread")]
async fn a_document_that_is_not_this_configuration_is_refused() {
    let root = TempDir::new().expect("a journey's own root");
    let path = root.path().join("config.toml");
    std::fs::write(&path, b"this is not = = a document\n").expect("a file is writable");

    let Err(refusal) = Server::start(&path).await else {
        panic!("a document that is not this configuration was accepted");
    };

    assert!(
        refusal.to_string().contains("config.toml"),
        "the refusal does not name the file: {refusal}"
    );
}

/// A configuration file that is not there is refused naming the path.
#[tokio::test(flavor = "multi_thread")]
async fn a_configuration_that_is_not_there_is_refused() {
    let root = TempDir::new().expect("a journey's own root");
    let path = root.path().join("nowhere.toml");

    let Err(refusal) = Server::start(&path).await else {
        panic!("a configuration that is not there was accepted");
    };

    assert!(
        refusal.to_string().contains("nowhere.toml"),
        "the refusal does not name the path: {refusal}"
    );
}

/// The declared field set is exactly what the configuration type carries.
///
/// The type's own generated schema is what this reads, so a field added to the
/// document and not to [`ConfigField::ALL`] fails here rather than being
/// silently unwalked. A section of this program's own is a `…Section` and is
/// recursed into; anything else is one value the operator supplies whole, and
/// the safety envelope is one of those — it is the contracts' own type and is
/// ruled on as a whole.
#[test]
fn the_declared_fields_are_exactly_what_the_configuration_type_carries() {
    let declared: BTreeSet<String> = ConfigField::ALL
        .iter()
        .map(|field| field.key().to_owned())
        .collect();

    assert_eq!(
        carried(&schema()),
        declared,
        "the configuration type and the declared field set have come apart"
    );

    for required in REQUIRED_FIELDS {
        assert!(
            declared.contains(required),
            "the configuration declares no `{required}`, which this program is required to take"
        );
    }
}

/// The reading refuses a type carrying a field the walk does not cover.
///
/// Driven over the committed schema with one property added, so that what
/// refuses the fixture is what reads the real pair.
#[test]
fn the_reading_refuses_a_field_the_walk_does_not_cover() {
    let mut altered = schema();
    altered["properties"]["surprise"] =
        printobserver_types::serde_json::json!({ "type": "string" });

    let carried = carried(&altered);

    assert!(
        carried.contains("surprise"),
        "the reading did not find the field added to the type: {carried:?}"
    );
    assert_ne!(
        carried,
        ConfigField::ALL
            .iter()
            .map(|field| field.key().to_owned())
            .collect::<BTreeSet<String>>(),
        "a type carrying a field the walk does not cover was accepted"
    );
}

/// The configuration type's own generated schema.
fn schema() -> Value {
    printobserver_types::contract::schema_of::<ConfigFile>()
}

/// Every dotted key one configuration schema carries.
fn carried(schema: &Value) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    collect(schema, schema, "", &mut found);
    found
}

/// Walk one schema's properties, recursing into this program's own sections.
fn collect(root: &Value, here: &Value, prefix: &str, found: &mut BTreeSet<String>) {
    let Some(properties) = here.get("properties").and_then(Value::as_object) else {
        return;
    };
    for (name, property) in properties {
        let dotted = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        match section_reference(property) {
            Some(reference) => {
                let target = &root["$defs"][reference];
                collect(root, target, &dotted, found);
            }
            None => {
                found.insert(dotted);
            }
        }
    }
}

/// The section this property refers to, when it refers to one of this
/// program's own.
fn section_reference(property: &Value) -> Option<&str> {
    let reference = property.get("$ref")?.as_str()?;
    let name = reference.strip_prefix("#/$defs/")?;
    name.ends_with("Section").then_some(name)
}

/// The state directory a server resolves is written the way its platform's own
/// tools write a path, so every image path it answers under it is one too.
///
/// On Windows resolving a path answers its verbatim form, `\\?\C:\…`; the
/// server writes the drive path that form names instead. On every other
/// platform the resolved path is already that, and is answered as it is.
#[tokio::test(flavor = "multi_thread")]
async fn the_resolved_state_directory_is_written_as_its_platform_writes_a_path() {
    let answering = silent_host().await;
    let root = TempDir::new().expect("a journey's own root");
    let path = crate::world::write(
        root.path(),
        &crate::world::document(root.path(), &base_url(&answering)),
    );

    let running = Server::start(&path).await.expect("the server starts");
    let resolved = running.config().state_dir.clone();
    running.stop().await;

    let expected = printobserver_server::plainly_written(
        root.path()
            .join("state")
            .canonicalize()
            .expect("the state directory resolves"),
    );
    assert_eq!(resolved, expected);
    assert!(
        !resolved.to_string_lossy().starts_with(r"\\?\"),
        "the state directory is written in its verbatim form: {}",
        resolved.display()
    );
}

/// A verbatim drive path is written as the drive path it names, and nothing
/// else is changed.
#[test]
fn only_a_verbatim_drive_path_is_rewritten() {
    use printobserver_server::plainly_written;

    for (given, written) in [
        (
            r"\\?\C:\ProgramData\printobserver\state",
            r"C:\ProgramData\printobserver\state",
        ),
        (r"\\?\d:\state", r"d:\state"),
        (r"\\?\UNC\server\share\state", r"\\?\UNC\server\share\state"),
        (r"\\?\Volume{0}\state", r"\\?\Volume{0}\state"),
        ("/var/lib/printobserver", "/var/lib/printobserver"),
        (
            r"C:\ProgramData\printobserver\state",
            r"C:\ProgramData\printobserver\state",
        ),
    ] {
        assert_eq!(
            plainly_written(PathBuf::from(given)),
            PathBuf::from(written),
            "{given} was written as something else"
        );
    }
}

/// The committed PowerShell installer.
fn the_powershell_installer() -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install-service.ps1"),
    )
    .expect("the committed PowerShell installer reads")
}

/// The line the PowerShell installer writes for the observation interval when
/// it is given none, as its committed script spells it.
fn the_powershell_installers_default_interval_line() -> String {
    let script = the_powershell_installer();
    let opened = "$Interval = '";
    let start = script
        .find(opened)
        .expect("the installer names its default interval line")
        + opened.len();
    let length = script[start..]
        .find('\'')
        .expect("the default interval line closes");
    script[start..start + length].to_owned()
}

/// The configuration the PowerShell installer writes, as its committed script
/// spells it, with the values that script interpolates given a root of this
/// journey's own and the interval line given, and the two values it leaves for
/// the operator filled in.
fn the_powershell_installers_configuration(root: &std::path::Path, interval: &str) -> String {
    let script = the_powershell_installer();
    let opened = "$configuration = @\"\n";
    let start = script
        .find(opened)
        .expect("the installer writes a configuration")
        + opened.len();
    let length = script[start..]
        .find("\n\"@")
        .expect("the configuration's here-string closes");
    let state = root.join("state");
    let skills = state.join("skills");
    let skill = skills.join("printobserver").join("SKILL.md");
    std::fs::create_dir_all(skill.parent().expect("the skill's directory"))
        .expect("the skill's directory is creatable");
    std::fs::write(&skill, "# A skill\n").expect("the skill is writable");
    script[start..start + length]
        .replace("$InstalledSkills", &skills.display().to_string())
        .replace("$InstalledSkill", &skill.display().to_string())
        .replace("$InstalledState", &state.display().to_string())
        .replace("$Interval", interval)
        .replace("api_key = \"\"", "api_key = \"a-provisioned-key\"")
        .replace(
            "shared_secret = \"\"",
            "shared_secret = \"a-shared-secret\"",
        )
}

/// The commented `[camera]` and `[obico]` examples an installer's
/// configuration carries, taken up with the token filled in.
fn with_the_examples_taken_up(configuration: &str) -> String {
    let markers = [
        "# [camera]",
        "# snapshot_url = ",
        "# [obico]",
        "# url = ",
        "# access_token = ",
        "# ml_api_url = ",
    ];
    let mut taken = 0;
    let lines: Vec<String> = configuration
        .lines()
        .map(|line| {
            if markers.iter().any(|marker| line.starts_with(marker)) {
                taken += 1;
                line.trim_start_matches("# ")
                    .replace("access_token = \"\"", "access_token = \"an-obico-token\"")
            } else {
                line.to_owned()
            }
        })
        .collect();
    assert_eq!(
        taken,
        markers.len(),
        "the configuration carries no full examples"
    );
    lines.join("\n")
}

/// The line the PowerShell installer writes for an interval it is given is
/// the interval the server's own parser reads.
#[test]
fn the_powershell_installers_configuration_reads_the_interval_it_was_given() {
    let root = TempDir::new().expect("a journey's own root");
    let configuration =
        the_powershell_installers_configuration(root.path(), "observation_interval_s = 60");

    let read =
        printobserver_server::ServerConfig::parse(&configuration, &root.path().join("config.toml"))
            .expect("the installer's configuration reads");

    assert_eq!(
        read.observation_interval,
        core::time::Duration::from_secs(60)
    );
}

/// The PowerShell installer's configuration is one the server's own parser
/// reads, before and after its `[camera]` and `[obico]` examples are taken up;
/// it grants the system `resume`, and its `[safety]` table opens a line of its
/// own.
#[test]
fn the_powershell_installers_configuration_reads_with_and_without_its_examples() {
    let root = TempDir::new().expect("a journey's own root");
    let configuration = the_powershell_installers_configuration(
        root.path(),
        &the_powershell_installers_default_interval_line(),
    );
    assert!(
        configuration.lines().any(|line| line == "[safety]"),
        "the [safety] table does not open a line of its own"
    );
    let path = root.path().join("config.toml");

    let as_written = printobserver_server::ServerConfig::parse(&configuration, &path)
        .expect("the installer's configuration reads");
    assert!(
        as_written.safety.actions[&printobserver_core::ActorClass::System]
            .contains(&printobserver_core::ActionKind::Resume),
        "the installer's configuration does not grant the system resume"
    );
    assert!(as_written.camera_snapshot_url.is_none());
    assert!(as_written.obico_api.is_none());
    assert_eq!(
        as_written.observation_interval,
        core::time::Duration::from_secs(printobserver_server::DEFAULT_OBSERVATION_INTERVAL_S),
        "the installer's configuration given no interval does not take the default"
    );

    let taken_up = printobserver_server::ServerConfig::parse(
        &with_the_examples_taken_up(&configuration),
        &path,
    )
    .expect("the configuration reads with its examples taken up");
    assert!(taken_up.camera_snapshot_url.is_some());
    assert!(taken_up.obico_api.is_some());
    assert!(taken_up.obico_ml_api_url.is_some());
}
