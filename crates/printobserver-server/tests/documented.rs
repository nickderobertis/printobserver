//! The numbers the agent-facing documents state are the ones this program runs
//! with.
//!
//! The skill and its references tell the agent how long a look may wait, how
//! long after its adjustment a print the detector paused is resumed, and what
//! `Obico` is told when it is. Each is a constant of the code — the core's
//! `MAX_LOOK_WAIT_S` and `DEFAULT_DETECTOR_RESUME_GRACE`, the `Obico` adapter's
//! `HANDLED_OVERWRITE` — and every passage stating one is read here and held to
//! it, so a constant that moves without its documents fails this rather than
//! leaving the agent working to a number the program no longer keeps.
//!
//! So is what the intervention policy says of the second frame a moved part is
//! held to: how long it is waited for, the shares that clear the finding and
//! leave it open, and the words an unconfirmed one is handed under.
//!
//! The architecture reference's inventory of the event kinds and the crate
//! declaring each is held to the checked-in schemas, whose `x-event-kind`
//! markers are written from each payload's own `KIND` and gated against the
//! types by the contracts' generation target.
//!
//! The service configurations an operator edits — the two installers' and the
//! real-print cases' — state the periodic observation's default interval
//! beside its key, and are held to the server's
//! `DEFAULT_OBSERVATION_INTERVAL_S` the same way.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use printobserver_core::{DEFAULT_DETECTOR_RESUME_GRACE, MAX_LOOK_WAIT_S, second_frame};
use printobserver_obico::HANDLED_OVERWRITE;
use printobserver_oneharness::UNCONFIRMED_HEADING;
use printobserver_panels::place::{IN_PLACE_SHARE, MOVED_SHARE};
use printobserver_server::DEFAULT_OBSERVATION_INTERVAL_S;
use printobserver_supervisor_api::NOT_CONFIRMED;

/// One document of the skill, its whitespace folded so that a passage reads
/// the same wherever it wraps.
fn document(relative: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../skills/printobserver")
        .join(relative);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} reads: {error}", path.display()));
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// How the skill, which is prose the agent reads, says a number of seconds.
///
/// Only the numbers the code keeps today are spelled here. A constant moved to
/// another is refused by name, which is the moment to rewrite the skill's
/// sentence and this spelling together.
fn spoken(seconds: u64) -> &'static str {
    match seconds {
        20 => "twenty seconds",
        other => panic!(
            "the skill says {other} seconds in words: spell it here and rewrite the skill's \
             sentence to it"
        ),
    }
}

/// What the policy says of the second frame a moved part is held to is what
/// the server does with one.
#[test]
fn the_stated_second_frame_is_the_one_the_server_takes() {
    let policy = document("reference/intervention-policy.md");
    let wait = second_frame::AT_MOST.as_secs();
    let (cleared, moved) = (IN_PLACE_SHARE * 100.0, MOVED_SHARE * 100.0);
    let heading = UNCONFIRMED_HEADING.trim_start_matches("## ");
    for passage in [
        format!("waits up to {wait} seconds for the head to move on"),
        format!("at most {cleared:.0}% of the part's walls reading as bare sheet"),
        format!("between {cleared:.0}% and the {moved:.0}% that says moved"),
        format!("under `{heading}`"),
        format!("`{NOT_CONFIRMED}`"),
    ] {
        assert!(policy.contains(&passage), "the policy says: {passage}");
    }
}

/// Every passage stating how long a look may wait states the core's limit.
#[test]
fn every_stated_look_wait_is_the_cores_limit() {
    let limit = u64::from(MAX_LOOK_WAIT_S);
    let figure = format!("at most {MAX_LOOK_WAIT_S}");
    for (relative, passage) in [
        ("SKILL.md", format!("may wait up to {limit} s;")),
        ("reference/api-and-clients.md", figure.clone()),
        ("reference/command-surface.md", figure.clone()),
        (
            "reference/command-surface.md",
            format!("`refused` for a wait over {MAX_LOOK_WAIT_S}"),
        ),
        ("reference/common-operations.md", figure.clone()),
    ] {
        assert!(
            document(relative).contains(&passage),
            "{relative} no longer says `{passage}`, which is how long the core lets a look wait"
        );
    }
}

/// Every passage stating when a print the detector paused is resumed states
/// the core's grace.
#[test]
fn every_stated_resume_grace_is_the_cores() {
    let grace = spoken(DEFAULT_DETECTOR_RESUME_GRACE.as_secs());
    for (relative, passage) in [
        (
            "SKILL.md",
            format!(
                "resumes {} s after your last one",
                DEFAULT_DETECTOR_RESUME_GRACE.as_secs()
            ),
        ),
        (
            "reference/intervention-policy.md",
            format!("{grace} after the agent's last such adjustment"),
        ),
    ] {
        assert!(
            document(relative).contains(&passage),
            "{relative} no longer says `{passage}`, which is when the core resumes the print"
        );
    }
}

/// The overwrite the intervention policy says `Obico` is told is the one the
/// adapter sends.
#[test]
fn the_stated_overwrite_is_the_one_obico_is_sent() {
    let passage = format!("with the overwrite `{HANDLED_OVERWRITE}`");
    assert!(
        document("reference/intervention-policy.md").contains(&passage),
        "the intervention policy no longer says `{passage}`, which is what the adapter sends"
    );
}

/// Every service configuration an operator edits states the default
/// observation interval, and what it costs over an eight-hour print, as the
/// interval the server runs under when the key is left out.
#[test]
fn every_stated_observation_interval_is_the_servers_default() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let turns = 8 * 60 * 60 / DEFAULT_OBSERVATION_INTERVAL_S;
    for relative in [
        "scripts/install-service.sh",
        "scripts/install-service.ps1",
        "tests/real-prints/service-config.toml",
    ] {
        let path = root.join(relative);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{} reads: {error}", path.display()));
        let folded = text
            .lines()
            .map(|line| line.trim_start_matches('#').trim())
            .collect::<Vec<_>>()
            .join(" ");
        for passage in [
            format!("observation_interval_s = {DEFAULT_OBSERVATION_INTERVAL_S}"),
            format!("Left out, every {DEFAULT_OBSERVATION_INTERVAL_S} seconds"),
            format!("an eight-hour print is {turns} turns"),
        ] {
            assert!(
                folded.contains(&passage),
                "{relative} does not say `{passage}`"
            );
        }
    }
}

/// Every configuration an operator edits, and the README's description of
/// the configuration, shows the optional `[camera] calibration` key, says what
/// it names, and says an invalid file is refused at start — the key the
/// server reads as `camera.calibration`.
#[test]
fn every_configuration_shows_the_camera_calibration() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let key = printobserver_server::ConfigField::CameraCalibration.key();
    let (table, field) = key.split_once('.').expect("a dotted key");
    for relative in [
        "scripts/install-service.sh",
        "scripts/install-service.ps1",
        "scripts/install.sh",
        "scripts/install.ps1",
        "tests/real-prints/service-config.toml",
    ] {
        let path = root.join(relative);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{} reads: {error}", path.display()));
        let lines: Vec<&str> = text
            .lines()
            .map(|line| line.trim_start_matches('#').trim())
            .collect();
        let in_table = lines
            .iter()
            .position(|line| *line == format!("[{table}]"))
            .unwrap_or_else(|| panic!("{relative} shows no [{table}] table"));
        assert!(
            lines[in_table..]
                .iter()
                .take_while(|line| !line.starts_with('[') || **line == format!("[{table}]"))
                .any(|line| line.starts_with(&format!("{field} = "))),
            "{relative} shows no `{field}` in its [{table}] table"
        );
        let folded = lines.join(" ");
        assert!(
            folded.contains("calibration file") && folded.contains("refuses to start"),
            "{relative} does not say what `{key}` names and that an invalid file is refused"
        );
    }
    let readme = std::fs::read_to_string(root.join("README.md")).expect("the README reads");
    assert!(
        readme.contains(&format!("`{key}` is optional")) && readme.contains("refuses to start"),
        "the README does not describe `{key}`"
    );
}

/// One count the way the architecture reference writes it, as a word.
fn counted(count: usize) -> &'static str {
    const WORDS: [&str; 61] = [
        "Zero",
        "One",
        "Two",
        "Three",
        "Four",
        "Five",
        "Six",
        "Seven",
        "Eight",
        "Nine",
        "Ten",
        "Eleven",
        "Twelve",
        "Thirteen",
        "Fourteen",
        "Fifteen",
        "Sixteen",
        "Seventeen",
        "Eighteen",
        "Nineteen",
        "Twenty",
        "Twenty-one",
        "Twenty-two",
        "Twenty-three",
        "Twenty-four",
        "Twenty-five",
        "Twenty-six",
        "Twenty-seven",
        "Twenty-eight",
        "Twenty-nine",
        "Thirty",
        "Thirty-one",
        "Thirty-two",
        "Thirty-three",
        "Thirty-four",
        "Thirty-five",
        "Thirty-six",
        "Thirty-seven",
        "Thirty-eight",
        "Thirty-nine",
        "Forty",
        "Forty-one",
        "Forty-two",
        "Forty-three",
        "Forty-four",
        "Forty-five",
        "Forty-six",
        "Forty-seven",
        "Forty-eight",
        "Forty-nine",
        "Fifty",
        "Fifty-one",
        "Fifty-two",
        "Fifty-three",
        "Fifty-four",
        "Fifty-five",
        "Fifty-six",
        "Fifty-seven",
        "Fifty-eight",
        "Fifty-nine",
        "Sixty",
    ];
    WORDS.get(count).copied().unwrap_or_else(|| {
        panic!("{count} kinds: spell the count here and in the architecture reference")
    })
}

/// Every event kind the checked-in schemas declare, by the crate declaring it.
fn declared_kinds() -> BTreeMap<String, BTreeSet<String>> {
    let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for crate_dir in std::fs::read_dir(&schemas).expect("the schemas read") {
        let crate_dir = crate_dir.expect("a schema directory").path();
        let Some(owner) = crate_dir.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(&crate_dir) else {
            continue;
        };
        for file in files {
            let path = file.expect("a schema file").path();
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{} reads: {error}", path.display()));
            let Ok(schema) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            if let Some(kind) = schema[printobserver_types::EVENT_KIND_MARKER].as_str() {
                found
                    .entry(owner.to_owned())
                    .or_default()
                    .insert(kind.to_owned());
            }
        }
    }
    found
}

/// Every name between backticks in one clause, in order.
fn quoted(clause: &str) -> Vec<String> {
    clause
        .split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

/// The architecture reference's inventory of the event kinds — how many, and
/// which crate declares each — is the one the checked-in schemas declare.
#[test]
fn the_stated_event_kinds_are_the_ones_the_schemas_declare() {
    let declared = declared_kinds();
    let total: usize = declared.values().map(BTreeSet::len).sum();
    let text = document("reference/architecture.md");
    let opening = format!(
        "{} kinds are declared today, each by its owner: ",
        counted(total)
    );
    let start = text
        .find(&opening)
        .unwrap_or_else(|| panic!("the architecture reference no longer says `{opening}`"))
        + opening.len();
    let passage = &text[start..];
    let passage = &passage[..passage
        .find(". ")
        .expect("the inventory ends with its sentence")];
    let stated: BTreeMap<String, BTreeSet<String>> = passage
        .split(';')
        .filter_map(|clause| {
            let mut names = quoted(clause).into_iter();
            let owner = names.next()?;
            Some((owner, names.collect()))
        })
        .collect();
    assert_eq!(
        stated, declared,
        "the architecture reference's event kinds are not the ones the schemas declare"
    );
}
