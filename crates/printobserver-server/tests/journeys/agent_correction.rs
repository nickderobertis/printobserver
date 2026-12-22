//! The agent's corrections are held to fixed limits by the policy, whatever it
//! asks: never a nozzle above the file's own target where the print is, nor
//! more than 10 C below it, and never a speed below 60% — configured in one
//! table, `[safety.agent_correction]`, and an operator held to the envelope's
//! ranges alone.
//!
//! Driven through the real server against the scripted `OctoPrint`; the bench,
//! its synthetic PETG file — 250 C, then 235 C, then 245 C — and what it
//! observes are in `support/correcting.rs`. What is asserted is the answer to
//! each request, the range a refusal carries, and what the scripted printer
//! received and holds.

use printobserver_types::serde_json::{Value, json};
use tempfile::TempDir;

use printobserver_octoprint::standin::ScriptedOctoPrint;
use printobserver_server::ServerConfig;

use crate::correcting::{
    Bench, FILE, FILE_C, FIRST_CHANGE_C, FIRST_CHANGE_LAYER, SECOND_CHANGE_C, SECOND_CHANGE_LAYER,
    Setup, allowed, assert_c, decided, gcode, speeds,
};
use crate::installed_detector::{INSTALLERS, template};
use crate::world::{SECRET, operator_verifier, set};

/// The agent's interval between changes in every install template, in
/// seconds.
const TEMPLATE_INTERVAL_S: i64 = 30;

/// A nozzle target the agent asks for, answering the answer.
async fn agents_nozzle(bench: &Bench, target_c: f64) -> Value {
    bench
        .agent(
            "set_tool_target_c",
            json!({ "tool": 0, "target_c": target_c }),
        )
        .await
}

/// A speed the agent asks for, answering the answer.
async fn agents_speed(bench: &Bench, factor: f64) -> Value {
    bench
        .agent("set_feedrate_factor", json!({ "factor": factor }))
        .await
}

/// The request was refused out of bounds with `range`, and nothing reached the
/// printer.
fn refused_within(answer: &Value, range: [f64; 2], sent_before: usize, bench: &Bench) {
    assert_eq!(decided(answer), "out_of_bounds", "{answer}");
    let [min, max] = allowed(answer);
    assert_c(min, range[0], &format!("the lower end: {answer}"));
    assert_c(max, range[1], &format!("the upper end: {answer}"));
    assert_eq!(
        bench.octoprint.heat_and_speed().len(),
        sent_before,
        "a refused request reached the printer: {answer}"
    );
}

/// The nozzle target was accepted and reached the printer.
fn nozzle_reached(answer: &Value, target_c: f64, bench: &Bench) {
    assert_eq!(decided(answer), "accepted", "{answer}");
    assert_eq!(answer["record"]["outcome"], json!("succeeded"), "{answer}");
    assert_c(bench.nozzle(), target_c, &answer.to_string());
}

/// An agent's nozzle above the file's 250 C, one 11 C below it, and a speed of
/// 59% are each refused with the range allowed and nothing sent; 10 C below
/// and 60% are accepted and reach the printer; an operator's same requests are
/// judged by the operator's own bounds.
#[tokio::test(flavor = "multi_thread")]
async fn the_agents_nozzle_and_speed_are_held_to_its_limits() {
    let bench = Bench::printing(Setup::petg()).await;
    // The agent sees its own limits before it asks; the operator, the print's.
    let bounds = bench.agents_bounds().await;
    assert_eq!(
        bounds["tool_target:0"],
        json!({ "min": 240.0, "max": 250.0 })
    );
    assert_eq!(bounds["feedrate"], json!({ "min": 0.6, "max": 1.5 }));
    let operators = bench
        .get(&format!("/prints/{}/context", bench.print_id))
        .await;
    assert_eq!(
        operators["context"]["bounds"]["allowed"]["tool_target:0"],
        json!({ "min": 0.0, "max": 260.0 })
    );
    let sent = bench.octoprint.heat_and_speed().len();
    refused_within(
        &agents_nozzle(&bench, 251.0).await,
        [240.0, 250.0],
        sent,
        &bench,
    );
    refused_within(
        &agents_nozzle(&bench, 239.0).await,
        [240.0, 250.0],
        sent,
        &bench,
    );
    refused_within(&agents_speed(&bench, 0.59).await, [0.6, 1.5], sent, &bench);

    nozzle_reached(&agents_nozzle(&bench, 240.0).await, 240.0, &bench);
    let slowed = agents_speed(&bench, 0.6).await;
    assert_eq!(decided(&slowed), "accepted", "{slowed}");
    assert_eq!(speeds(&bench.octoprint.heat_and_speed()), [60.0]);

    // The operator is held to the envelope's ranges alone.
    for target_c in [251.0, 239.0] {
        let answer = bench
            .operator(
                "set_tool_target_c",
                json!({ "tool": 0, "target_c": target_c }),
            )
            .await;
        nozzle_reached(&answer, target_c, &bench);
    }
    let answer = bench
        .operator("set_feedrate_factor", json!({ "factor": 0.59 }))
        .await;
    assert_eq!(decided(&answer), "accepted", "{answer}");
    assert_eq!(speeds(&bench.octoprint.heat_and_speed()), [60.0, 59.0]);
}

/// Changing `[safety.agent_correction]` moves both limits.
#[tokio::test(flavor = "multi_thread")]
async fn the_configuration_table_moves_both_limits() {
    let bench = Bench::printing(Setup {
        edit: |document| {
            let table: toml::Value = toml::from_str("nozzle_below_file_c = 5\nfeedrate_min = 0.8")
                .expect("the table parses");
            set(document, "safety.agent_correction", table);
        },
        ..Setup::petg()
    })
    .await;
    let sent = bench.octoprint.heat_and_speed().len();
    refused_within(
        &agents_nozzle(&bench, 244.0).await,
        [245.0, 250.0],
        sent,
        &bench,
    );
    refused_within(&agents_speed(&bench, 0.79).await, [0.8, 1.5], sent, &bench);
    nozzle_reached(&agents_nozzle(&bench, 245.0).await, 245.0, &bench);
    let slowed = agents_speed(&bench, 0.8).await;
    assert_eq!(decided(&slowed), "accepted", "{slowed}");
    assert_eq!(speeds(&bench.octoprint.heat_and_speed()), [80.0]);
}

/// In a file setting 250 C, then 235 C, then 245 C, the agent's nozzle is
/// judged against the target in force where the print is: 240 to 250 C before
/// the first change, 225 to 235 C past it, 235 to 245 C past the second. Both
/// ends are accepted and reach the printer, one degree beyond either is refused
/// with that stretch's range and nothing sent, and short of a change the old
/// range holds.
#[tokio::test(flavor = "multi_thread")]
async fn the_nozzle_limits_follow_the_file_position() {
    let bench = Bench::printing(Setup::petg()).await;
    let stretch = |file_c: f64| [file_c - 10.0, file_c];
    for (position, range) in [
        (bench.gcode.in_layer(10), stretch(FILE_C)),
        (bench.gcode.start_of(FIRST_CHANGE_LAYER), stretch(FILE_C)),
        (
            bench.gcode.in_layer(FIRST_CHANGE_LAYER),
            stretch(FIRST_CHANGE_C),
        ),
        (
            bench.gcode.start_of(SECOND_CHANGE_LAYER),
            stretch(FIRST_CHANGE_C),
        ),
        (
            bench.gcode.in_layer(SECOND_CHANGE_LAYER),
            stretch(SECOND_CHANGE_C),
        ),
    ] {
        bench.at(position).await;
        let [low, high] = range;
        for beyond in [low - 1.0, high + 1.0] {
            let sent = bench.octoprint.heat_and_speed().len();
            refused_within(&agents_nozzle(&bench, beyond).await, range, sent, &bench);
        }
        for end in [low, high] {
            nozzle_reached(&agents_nozzle(&bench, end).await, end, &bench);
        }
    }
}

/// Under the configuration each of the four install scripts writes — its grants
/// as written and no `[safety.agent_correction]` in it — the agent's 245 C on a
/// file setting 250 C, more part cooling and 80% speed are accepted and reach
/// the printer, and 239 C and 59% are refused with the default range.
#[tokio::test(flavor = "multi_thread")]
async fn the_agent_can_correct_on_an_installation_as_shipped() {
    for installer in INSTALLERS {
        let bench = installed(installer).await;
        let step = || bench.clock.step(TEMPLATE_INTERVAL_S + 1);

        step();
        let sent = bench.octoprint.heat_and_speed().len();
        refused_within(
            &agents_nozzle(&bench, 239.0).await,
            [240.0, 250.0],
            sent,
            &bench,
        );
        step();
        refused_within(&agents_speed(&bench, 0.59).await, [0.6, 1.5], sent, &bench);

        step();
        nozzle_reached(&agents_nozzle(&bench, 245.0).await, 245.0, &bench);
        step();
        let received = bench.octoprint.printer_received().len();
        let cooled = bench
            .agent("set_fan_percent", json!({ "percent": 100.0 }))
            .await;
        assert_eq!(decided(&cooled), "accepted", "{installer}: {cooled}");
        assert_eq!(
            bench.octoprint.printer_received()[received..],
            ["M106 S255".to_owned()],
            "{installer}"
        );
        step();
        let slowed = agents_speed(&bench, 0.8).await;
        assert_eq!(decided(&slowed), "accepted", "{installer}: {slowed}");
        assert_eq!(
            speeds(&bench.octoprint.heat_and_speed()),
            [80.0],
            "{installer}"
        );
    }
}

/// A bench under the configuration one committed installer writes, pointed at
/// a scripted printer holding the PETG file, with nothing else changed.
async fn installed(installer: &str) -> Bench {
    let root = TempDir::new().expect("a journey's own root");
    let state = root.path().join("state");
    let skill = state.join("skills").join("printobserver").join("SKILL.md");
    std::fs::create_dir_all(skill.parent().expect("the skill's directory"))
        .expect("the skill's directory is creatable");
    std::fs::write(&skill, "# A skill\n").expect("the skill is writable");
    let octoprint = ScriptedOctoPrint::start();
    let file = gcode("PETG", FILE_C, FIRST_CHANGE_C);
    octoprint.holds_file(FILE, file.text.clone().into_bytes(), 1_000.0);
    octoprint.targets(FILE_C, 85.0);
    octoprint.tools_read(FILE_C);
    octoprint.reports(
        "Operational",
        printobserver_octoprint::standin::JobScript::idle(),
    );
    let mut document: toml::Value =
        toml::from_str(&template(installer, &state)).expect("the template is a document");
    assert!(
        document["safety"].get("agent_correction").is_none(),
        "{installer} writes a `[safety.agent_correction]` table"
    );
    let mut put = |dotted: &str, value: String| {
        set(&mut document, dotted, toml::Value::String(value));
    };
    put("listen", "127.0.0.1:0".to_owned());
    put("octoprint.url", octoprint.base_url());
    put("octoprint.api_key", octoprint.api_key());
    put("ingress.shared_secret", SECRET.to_owned());
    document
        .as_table_mut()
        .expect("the configuration is a table")
        .insert(
            "api".to_owned(),
            toml::Value::Table(toml::Table::from_iter([(
                "credential_verifier".to_owned(),
                toml::Value::String(operator_verifier()),
            )])),
        );
    let path = root.path().join("config.toml");
    std::fs::write(
        &path,
        toml::to_string(&document).expect("the configuration renders"),
    )
    .expect("the configuration is writable");
    let config = ServerConfig::load(&path).expect("the template's configuration reads");
    Bench::boot(root, config, octoprint, file, "PETG", "textured-pei").await
}
