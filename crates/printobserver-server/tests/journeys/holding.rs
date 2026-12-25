//! A setting the operator keeps for one print, through the real server and the
//! real `OctoPrint` adapter.
//!
//! What is asserted is what a client observes — the answers, the context and
//! the history — and what the scripted printer received: that the agent may
//! not change what is kept, and that nothing else is held back by it.

use printobserver_types::serde_json::{Value, json};

use crate::correcting::{Bench, FILE_C, Setup, assert_c, decided};
use crate::world::set;

/// The operations beside the action vocabulary these journeys drive.
pub const DRIVEN_THERE: [&str; 1] = [printobserver_server::HOLD_SETTING];

/// Synthetic: the file's start G-code handing the chamber's fans to the
/// firmware.
const FILE_FANS: &str = "M106 P3 R";

/// Synthetic: the chamber target the file's start G-code sets.
const FILE_CHAMBER: &str = "M141 S35";

/// How one setting is asked for: the setting, the action that changes it, what
/// the agent asks for and what the operator asks for.
type Asked = (&'static str, &'static str, Value, Value);

/// Every setting an operator can keep.
fn settings() -> [Asked; 6] {
    [
        (
            "feedrate",
            "set_feedrate_factor",
            json!({ "factor": 0.8 }),
            json!({ "factor": 0.9 }),
        ),
        (
            "flowrate",
            "set_flowrate_factor",
            json!({ "factor": 0.95 }),
            json!({ "factor": 1.05 }),
        ),
        (
            "bed_target",
            "set_bed_target_c",
            json!({ "target_c": 80.0 }),
            json!({ "target_c": 82.0 }),
        ),
        (
            "fan",
            "set_fan_percent",
            json!({ "percent": 30.0 }),
            json!({ "percent": 40.0 }),
        ),
        (
            "chamber_fan",
            "set_chamber_fan",
            json!({ "percent": 60.0 }),
            json!({ "percent": 50.0 }),
        ),
        (
            "tool_target:0",
            "set_tool_target_c",
            json!({ "tool": 0, "target_c": 245.0 }),
            json!({ "tool": 0, "target_c": 240.0 }),
        ),
    ]
}

/// Grant the agent every adjustment beside what every template grants it.
fn grant_the_agent_every_adjustment(document: &mut toml::Value) {
    let words = [
        "pause",
        "set_feedrate_factor",
        "set_flowrate_factor",
        "set_tool_target_c",
        "set_bed_target_c",
        "set_fan_percent",
        "restore_chamber",
        "set_chamber_fan",
    ]
    .iter()
    .map(|kind| toml::Value::String((*kind).to_owned()))
    .collect();
    set(document, "safety.actions.agent", toml::Value::Array(words));
}

/// A PETG print whose agent may ask for every adjustment, with the file's
/// chamber lines sent.
async fn printing() -> Bench {
    let bench = Bench::printing(Setup {
        edit: grant_the_agent_every_adjustment,
        start: &[FILE_CHAMBER, FILE_FANS],
        ..Setup::petg()
    })
    .await;
    bench.octoprint.has_heated_chamber(true);
    bench.octoprint.sends_from_file(&[FILE_CHAMBER, FILE_FANS]);
    bench.polled(2).await;
    bench
}

/// Everything the printer has received and the targets it holds.
fn at_the_printer(bench: &Bench) -> (Vec<String>, (f64, f64)) {
    (
        bench.octoprint.printer_received(),
        bench.octoprint.reported_targets(),
    )
}

/// Keep one setting, or release it, answering what was recorded.
async fn hold(bench: &Bench, setting: &str, held: bool) -> Value {
    let answer = bench.hold(setting, held).await;
    assert_eq!(answer["setting"], json!(setting), "{answer}");
    assert_eq!(answer["held"], json!(held), "{answer}");
    assert_eq!(
        answer["reason"],
        json!("the operator wants it left"),
        "{answer}"
    );
    answer
}

/// Whether an action was carried out.
fn carried_out(answer: &Value) {
    assert_eq!(decided(answer), "accepted", "{answer}");
    assert_eq!(answer["record"]["outcome"], json!("succeeded"), "{answer}");
}

/// Whether the agent's request was refused because the operator keeps
/// `setting`.
fn refused_as_held(answer: &Value, setting: &str) {
    assert_eq!(
        answer["record"]["decision"],
        json!({ "rejected": { "held_by_operator": { "adjustable": setting } } }),
        "{answer}"
    );
}

/// The settings the print's context says are kept.
async fn held_settings(bench: &Bench) -> Value {
    bench.context().await["held_settings"].clone()
}

/// For each setting in turn: while the operator keeps it the agent's request
/// to change it is refused naming it and the printer receives nothing, the
/// operator's own change goes through, and once it is released the agent's
/// same request goes through.
#[tokio::test(flavor = "multi_thread")]
async fn the_agent_may_not_change_a_kept_setting_until_it_is_released() {
    let bench = printing().await;
    for (setting, action, agents, operators) in settings() {
        let before = at_the_printer(&bench);
        hold(&bench, setting, true).await;
        let refused = bench.agent(action, agents.clone()).await;
        refused_as_held(&refused, setting);
        bench.polled(2).await;
        assert_eq!(at_the_printer(&bench), before, "{setting}");

        carried_out(&bench.operator(action, operators).await);
        let changed = at_the_printer(&bench);
        assert_ne!(changed, before, "{setting}");
        refused_as_held(&bench.agent(action, agents.clone()).await, setting);

        hold(&bench, setting, false).await;
        carried_out(&bench.agent(action, agents).await);
        assert_ne!(at_the_printer(&bench), changed, "{setting}");
    }
    let recorded = bench.events("setting_held").await;
    assert_eq!(recorded.len(), 12, "{recorded:?}");
    assert_eq!(held_settings(&bench).await, json!([]));
}

/// With the chamber's fans kept, the agent's change to a setting that is not
/// kept goes through, as do its `restore_chamber` — which sends the fans the
/// speed they stand at — a pause, what the resume puts back, and a cancel.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_but_the_agents_own_change_is_held_back() {
    let bench = printing().await;
    carried_out(
        &bench
            .operator("set_chamber_fan", json!({ "percent": 40.0 }))
            .await,
    );
    hold(&bench, "chamber_fan", true).await;
    carried_out(
        &bench
            .agent("set_fan_percent", json!({ "percent": 30.0 }))
            .await,
    );

    let from = bench.octoprint.printer_received().len();
    carried_out(&bench.agent("restore_chamber", json!({})).await);
    let sent = bench.octoprint.printer_received()[from..].to_vec();
    assert_eq!(sent, [FILE_CHAMBER, "M106 P3 S102"], "{sent:?}");

    let at = bench.gcode.in_layer(12);
    carried_out(&bench.agent("pause", json!({})).await);
    bench.reports("Pausing", at).await;
    bench.reports("Paused", at).await;
    carried_out(
        &bench
            .operator("resume", json!({ "user_approved": true }))
            .await,
    );
    bench.reports("Printing", at).await;
    let from = bench.octoprint.printer_received().len();
    bench.at(bench.gcode.in_layer(13)).await;
    let restored = bench.until("resume_restored", 1).await;
    let fans = restored[0]["payload"]["items"]
        .as_array()
        .expect("the record lists its items")
        .iter()
        .find(|item| item["setting"] == "chamber_fans")
        .cloned()
        .unwrap_or_else(|| panic!("the fans are put back: {restored:?}"));
    assert_eq!(fans["value"], json!({ "percent": 40.0 }), "{fans}");
    let sent = bench.octoprint.printer_received()[from..].to_vec();
    assert!(sent.iter().any(|line| line == "M106 P3 S102"), "{sent:?}");

    carried_out(&bench.operator("cancel", json!({})).await);
}

/// The agent may neither keep a setting nor release one the operator keeps:
/// each is refused as an action it may not ask for, and is recorded nowhere.
#[tokio::test(flavor = "multi_thread")]
async fn the_agent_may_neither_keep_nor_release_a_setting() {
    let bench = printing().await;
    hold(&bench, "fan", true).await;
    for (setting, held) in [("flowrate", true), ("fan", false)] {
        let (status, answer) = bench.agent_holds(setting, held).await;
        assert_eq!(status, reqwest::StatusCode::CONFLICT, "{answer}");
        assert_eq!(
            answer,
            json!({
                "setting": setting,
                "decision": { "rejected": { "actor_may_not_request": {
                    "actor_class": "agent", "action": "hold_setting",
                } } },
            })
        );
    }
    assert_eq!(bench.events("setting_held").await.len(), 1);
    refused_as_held(
        &bench
            .agent("set_fan_percent", json!({ "percent": 30.0 }))
            .await,
        "fan",
    );
}

/// A hold still stands after the server restarts, and does not reach the next
/// print.
#[tokio::test(flavor = "multi_thread")]
async fn a_hold_survives_a_restart_and_ends_with_its_print() {
    let mut bench = printing().await;
    hold(&bench, "feedrate", true).await;
    bench.restart().await;
    let before = at_the_printer(&bench);
    refused_as_held(
        &bench
            .agent("set_feedrate_factor", json!({ "factor": 0.8 }))
            .await,
        "feedrate",
    );
    assert_eq!(at_the_printer(&bench), before);

    let ended = bench.print_id.clone();
    bench.starts_the_next_print("PETG", "textured-pei").await;
    assert_ne!(bench.print_id, ended);
    assert_eq!(held_settings(&bench).await, json!([]));
    let over = bench.get(&format!("/prints/{ended}/context")).await;
    assert_eq!(over["context"]["held_settings"], json!([]), "{over}");
    carried_out(
        &bench
            .agent("set_feedrate_factor", json!({ "factor": 0.8 }))
            .await,
    );
}

/// The operator keeps a setting the agent's timed change still stands on: the
/// time running out sends nothing, the value stands, and it still stands once
/// the hold is released and the time has long run out.
#[tokio::test(flavor = "multi_thread")]
async fn a_timed_change_of_the_agents_stops_being_timed_when_its_setting_is_kept() {
    for (setting, action, agents, _) in settings() {
        let bench = printing().await;
        let mut timed = agents;
        timed["duration_s"] = json!(60);
        carried_out(&bench.agent(action, timed).await);
        let kept = hold(&bench, setting, true).await;
        let stands = at_the_printer(&bench);

        bench.clock.step(61);
        bench.polled(6).await;
        assert_eq!(at_the_printer(&bench), stands, "{setting}");
        let settled = bench.until("intervention_expired", 1).await;
        assert_eq!(
            settled[0]["payload"]["outcome"],
            json!("held_by_operator"),
            "{settled:?}"
        );
        assert_eq!(
            held_settings(&bench).await,
            json!([{ "setting": setting, "value": kept["value"] }])
        );

        hold(&bench, setting, false).await;
        bench.clock.step(600);
        bench.polled(6).await;
        assert_eq!(at_the_printer(&bench), stands, "{setting}, once released");
        assert_eq!(bench.events("intervention_expired").await.len(), 1);
    }
}

/// A timed change the operator asked for is still timed while they keep its
/// setting: it ends when it was asked to, putting back what it replaced, and
/// the hold then stands at that.
#[tokio::test(flavor = "multi_thread")]
async fn a_timed_change_of_the_operators_still_ends_while_its_setting_is_kept() {
    let bench = printing().await;
    for (percent, duration_s) in [(json!(40.0), Value::Null), (json!(60.0), json!(60))] {
        let mut fields = json!({ "percent": percent });
        if !duration_s.is_null() {
            fields["duration_s"] = duration_s;
        }
        carried_out(&bench.operator("set_chamber_fan", fields).await);
    }
    let kept = hold(&bench, "chamber_fan", true).await;
    assert_eq!(kept["value"], json!({ "percent": 60.0 }), "{kept}");

    bench.clock.step(61);
    let settled = bench.until("intervention_expired", 1).await;
    assert_eq!(settled[0]["payload"]["outcome"], json!("restored"));
    assert_eq!(
        bench.octoprint.printer_received().last(),
        Some(&"M106 P3 S102".to_owned())
    );
    assert_eq!(
        held_settings(&bench).await,
        json!([{ "setting": "chamber_fan", "value": { "percent": 40.0 } }])
    );
}

/// While the operator keeps the nozzle, the agent's speed goes through, the
/// nozzle stays where it was, and the answer says why.
#[tokio::test(flavor = "multi_thread")]
async fn the_nozzle_follows_no_speed_while_it_is_kept() {
    let bench = printing().await;
    hold(&bench, "tool_target:0", true).await;
    let slowed = bench
        .agent("set_feedrate_factor", json!({ "factor": 0.7 }))
        .await;
    carried_out(&slowed);
    let said = slowed["nozzle"]["message"].as_str().unwrap_or_default();
    assert!(said.contains("the operator holds it"), "{slowed}");
    bench.polled(4).await;
    assert_c(bench.nozzle(), FILE_C, "the kept nozzle target");

    // Released, the same slow-down takes the nozzle with it.
    hold(&bench, "tool_target:0", false).await;
    carried_out(
        &bench
            .agent("set_feedrate_factor", json!({ "factor": 0.65 }))
            .await,
    );
    assert!(bench.nozzle() < FILE_C, "{}", bench.nozzle());
}

/// A hold answers, records and shows in the context the value the setting
/// stands at; the context follows the operator's later change, and still
/// states it after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn a_hold_states_the_value_kept_and_the_context_follows_it() {
    let mut bench = printing().await;
    let automatic = hold(&bench, "chamber_fan", true).await;
    assert_eq!(automatic["value"], json!("automatic"), "{automatic}");
    assert_eq!(
        held_settings(&bench).await,
        json!([{ "setting": "chamber_fan", "value": "automatic" }])
    );
    hold(&bench, "chamber_fan", false).await;

    carried_out(
        &bench
            .operator("set_chamber_fan", json!({ "percent": 40.0 }))
            .await,
    );
    carried_out(
        &bench
            .operator("set_flowrate_factor", json!({ "factor": 0.95 }))
            .await,
    );
    let kept = [
        ("chamber_fan", json!({ "percent": 40.0 })),
        ("flowrate", json!({ "percent": 95.0 })),
        ("tool_target:0", json!({ "celsius": FILE_C })),
    ];
    for (setting, value) in &kept {
        assert_eq!(hold(&bench, setting, true).await["value"], *value);
        let recorded = bench.events("setting_held").await;
        let newest = &recorded.last().expect("the hold is recorded")["payload"];
        assert_eq!(
            *newest,
            json!({
                "setting": setting,
                "held": true,
                "reason": "the operator wants it left",
                "value": value,
            })
        );
    }
    let stated = |fans: f64, flow: f64, nozzle: f64| {
        let mut stated = vec![
            json!({ "setting": "chamber_fan", "value": { "percent": fans } }),
            json!({ "setting": "flowrate", "value": { "percent": flow } }),
            json!({ "setting": "tool_target:0", "value": { "celsius": nozzle } }),
        ];
        stated.sort_by_key(|held| held["setting"].to_string());
        Value::Array(stated)
    };
    let sorted = |held: Value| {
        let mut held = held.as_array().cloned().unwrap_or_default();
        held.sort_by_key(|held| held["setting"].to_string());
        Value::Array(held)
    };
    assert_eq!(
        sorted(held_settings(&bench).await),
        stated(40.0, 95.0, FILE_C)
    );

    for (action, fields) in [
        ("set_chamber_fan", json!({ "percent": 60.0 })),
        ("set_flowrate_factor", json!({ "factor": 1.05 })),
        ("set_tool_target_c", json!({ "tool": 0, "target_c": 240.0 })),
    ] {
        carried_out(&bench.operator(action, fields).await);
    }
    bench.polled(2).await;
    assert_eq!(
        sorted(held_settings(&bench).await),
        stated(60.0, 105.0, 240.0)
    );
    bench.restart().await;
    assert_eq!(
        sorted(held_settings(&bench).await),
        stated(60.0, 105.0, 240.0)
    );
    // The fans restoring the chamber sends are the ones kept before it.
    let from = bench.octoprint.printer_received().len();
    carried_out(&bench.agent("restore_chamber", json!({})).await);
    let sent = bench.octoprint.printer_received()[from..].to_vec();
    assert!(sent.iter().any(|line| line == "M106 P3 S153"), "{sent:?}");
}

/// A setting nothing says the value of is kept with none, in the answer, the
/// history and the context.
#[tokio::test(flavor = "multi_thread")]
async fn a_setting_whose_value_is_not_known_is_kept_with_none() {
    let bench = Bench::printing(Setup::petg()).await;
    let answer = hold(&bench, "feedrate", true).await;
    assert!(answer.get("value").is_none(), "{answer}");
    let recorded = bench.events("setting_held").await;
    assert!(
        recorded[0]["payload"].get("value").is_none(),
        "{recorded:?}"
    );
    assert_eq!(
        held_settings(&bench).await,
        json!([{ "setting": "feedrate" }])
    );
}
