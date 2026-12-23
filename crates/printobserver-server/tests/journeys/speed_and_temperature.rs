//! One rule for speed and temperature: a speed set through printobserver, by
//! the agent or an operator, brings the nozzle with it by material.
//!
//! Driven through the real server against the scripted `OctoPrint`; the bench,
//! its synthetic PETG file and what it observes are in `support/correcting.rs`.
//! What is asserted is what a client and the machine observe: the answer to
//! each speed change, the `nozzle_followed_speed` records in the print's
//! history, and the nozzle targets and speeds the scripted printer received,
//! in the order it received them.

use printobserver_octoprint::standin::HeatOrSpeed;
use printobserver_types::serde_json::{Value, json};

use crate::correcting::{
    Bench, FILE_C, FIRST_CHANGE_C, FIRST_CHANGE_LAYER, PLA_C, SECOND_CHANGE_C, SECOND_CHANGE_LAYER,
    Setup, assert_c, decided, nozzles, speeds,
};

/// The documented wait for the nozzle to heat before a speed rise, in seconds.
const HEAT_WAIT_S: i64 = 120;

/// Who asks for a speed.
#[derive(Debug, Clone, Copy)]
enum Asker {
    /// The supervising agent, inside a turn.
    Agent,
    /// An operator.
    Operator,
}

/// Both askers, in the order the journeys walk them.
const ASKERS: [Asker; 2] = [Asker::Agent, Asker::Operator];

/// Ask for one action as one asker.
async fn ask(bench: &Bench, asker: Asker, action: &str, fields: Value) -> Value {
    match asker {
        Asker::Agent => bench.agent(action, fields).await,
        Asker::Operator => bench.operator(action, fields).await,
    }
}

/// Set the speed as one asker, and answer the answer.
async fn speed(bench: &Bench, asker: Asker, factor: f64) -> Value {
    let answer = ask(
        bench,
        asker,
        "set_feedrate_factor",
        json!({ "factor": factor }),
    )
    .await;
    assert_eq!(decided(&answer), "accepted", "{asker:?} {factor}: {answer}");
    answer
}

/// The `nozzle_followed_speed` records, oldest first.
async fn followed(bench: &Bench) -> Vec<Value> {
    bench.events("nozzle_followed_speed").await
}

/// The sentence the answer gives of the nozzle.
fn said(answer: &Value) -> String {
    answer["nozzle"]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("the answer says nothing of the nozzle: {answer}"))
        .to_owned()
}

/// On a PETG print sliced at 250 C, speeds of 95%, 90%, 84%, 80%, 72%, 60% and
/// back to 100% leave the nozzle at 250, 250, 247, 245, 243, 240 and 250 C,
/// whoever asked.
#[tokio::test(flavor = "multi_thread")]
async fn the_nozzle_follows_each_petg_speed_whoever_asks() {
    for asker in ASKERS {
        let bench = Bench::printing(Setup::petg()).await;
        for (factor, nozzle_c) in [
            (0.95, 250.0),
            (0.9, 250.0),
            (0.84, 247.0),
            (0.8, 245.0),
            (0.72, 243.0),
            (0.6, 240.0),
            (1.0, 250.0),
        ] {
            speed(&bench, asker, factor).await;
            assert_c(bench.nozzle(), nozzle_c, &format!("{asker:?} at {factor}"));
        }
    }
}

/// 100% to 80% records one `nozzle_followed_speed` of 0.8, PETG, 250 to 245
/// C, `lowered`, and back to 100% one of 1.0, PETG, 245 to 250 C,
/// `returned`; each message is one sentence naming the speed, the material and
/// both temperatures, and the answer gives the same sentence — whoever asked.
#[tokio::test(flavor = "multi_thread")]
async fn each_speed_that_moves_the_nozzle_writes_one_record_and_says_it() {
    for asker in ASKERS {
        let bench = Bench::printing(Setup::petg()).await;
        let slowed = speed(&bench, asker, 0.8).await;
        let records = followed(&bench).await;
        assert_eq!(records.len(), 1, "{asker:?}: {records:?}");
        let lowered = &records[0]["payload"];
        assert_eq!(lowered["feedrate_factor"], json!(0.8), "{lowered}");
        assert_eq!(lowered["material"], json!("PETG"), "{lowered}");
        assert_eq!(lowered["from_c"], json!(250.0), "{lowered}");
        assert_eq!(lowered["to_c"], json!(245.0), "{lowered}");
        assert_eq!(lowered["outcome"], json!("lowered"), "{lowered}");
        assert_eq!(lowered["message"], json!(said(&slowed)), "{slowed}");
        one_sentence_naming(&said(&slowed), &["80%", "PETG", "250 C", "245 C"]);

        let restored = speed(&bench, asker, 1.0).await;
        let records = followed(&bench).await;
        assert_eq!(records.len(), 2, "{asker:?}: {records:?}");
        let returned = &records[1]["payload"];
        assert_eq!(returned["feedrate_factor"], json!(1.0), "{returned}");
        assert_eq!(returned["material"], json!("PETG"), "{returned}");
        assert_eq!(returned["from_c"], json!(245.0), "{returned}");
        assert_eq!(returned["to_c"], json!(250.0), "{returned}");
        assert_eq!(returned["outcome"], json!("returned"), "{returned}");
        assert_eq!(returned["message"], json!(said(&restored)), "{restored}");
        one_sentence_naming(&said(&restored), &["100%", "PETG", "245 C", "250 C"]);
    }
}

/// A temporary slow-down that expires puts the speed and the nozzle back,
/// recording `returned` once — heating first — whoever asked.
#[tokio::test(flavor = "multi_thread")]
async fn an_expiring_slow_down_puts_both_back() {
    for asker in ASKERS {
        let bench = Bench::printing(Setup::petg()).await;
        ask(
            &bench,
            asker,
            "set_feedrate_factor",
            json!({ "factor": 0.8, "duration_s": 60 }),
        )
        .await;
        assert_c(bench.nozzle(), 245.0, &format!("{asker:?}"));
        bench.octoprint.tools_read(245.0);
        let before = bench.octoprint.heat_and_speed().len();
        bench.clock.step(61);
        let received = bench.until_received(before + 2).await;
        assert_eq!(
            received[before..],
            [
                HeatOrSpeed::Nozzle { target_c: 250.0 },
                HeatOrSpeed::Speed { percent: 100.0 }
            ],
            "{asker:?}"
        );
        let records = bench.until("nozzle_followed_speed", 2).await;
        let returned = &records[1]["payload"];
        assert_eq!(returned["feedrate_factor"], json!(1.0), "{returned}");
        assert_eq!(returned["from_c"], json!(245.0), "{returned}");
        assert_eq!(returned["to_c"], json!(250.0), "{returned}");
        assert_eq!(returned["outcome"], json!("returned"), "{returned}");
        let expired = bench.until("intervention_expired", 1).await;
        assert_eq!(expired[0]["payload"]["outcome"], json!("restored"));
    }
}

/// A slow-down whose `M220` the host's terminal shows only after a minute of
/// supervision has passed is still printobserver's own: no `not_followed` is
/// recorded of it, while a speed somebody else sends after it is — whoever
/// asked for the slow-down.
///
/// The wait for that line is one on a real socket, so the minute the clock
/// steps meanwhile does not end it.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_down_shown_late_on_the_terminal_is_still_printobservers_own() {
    for asker in ASKERS {
        let bench = Bench::printing(Setup::petg()).await;
        bench.octoprint.holds_back_commands("M220");
        speed(&bench, asker, 0.8).await;
        bench.clock.step(61);
        bench.octoprint.pushes_logs(&["Send: M220 S80"]);
        // Pushed lines are read in order, so once the client's speed after it
        // is recorded, the slow-down's own line has been read.
        bench.octoprint.sends_every_command();
        bench.sent_by_a_client("M220 S70");
        let records = bench.until("nozzle_followed_speed", 2).await;
        let outcomes: Vec<(&Value, &Value)> = records
            .iter()
            .map(|record| {
                (
                    &record["payload"]["outcome"],
                    &record["payload"]["feedrate_factor"],
                )
            })
            .collect();
        assert_eq!(
            outcomes,
            [
                (&json!("lowered"), &json!(0.8)),
                (&json!("not_followed"), &json!(0.7)),
            ],
            "{asker:?}: {records:?}"
        );
    }
}

/// Going from 60% to 100% sends 250 C first and 100% only once the nozzle
/// reads 245 C or more, whether asked for or by an expiring slow-down; going
/// from 100% to 60% sends 60% first, then 240 C.
#[tokio::test(flavor = "multi_thread")]
async fn a_print_is_never_sped_up_before_its_nozzle_is_warm() {
    for asker in ASKERS {
        let bench = Bench::printing(Setup::petg()).await;
        let before = bench.octoprint.heat_and_speed().len();
        speed(&bench, asker, 0.6).await;
        assert_eq!(
            bench.octoprint.heat_and_speed()[before..],
            [
                HeatOrSpeed::Speed { percent: 60.0 },
                HeatOrSpeed::Nozzle { target_c: 240.0 }
            ],
            "{asker:?}"
        );
        bench.octoprint.tools_read(240.0);
        let asked = bench.octoprint.heat_and_speed().len();
        let rising = {
            let bench = &bench;
            async move { speed(bench, asker, 1.0).await }
        };
        let warming = async {
            let received = bench.until_received(asked + 1).await;
            assert_eq!(
                received[asked..],
                [HeatOrSpeed::Nozzle { target_c: 250.0 }],
                "{asker:?}"
            );
            bench.polled(3).await;
            bench.octoprint.tools_read(244.0);
            bench.polled(3).await;
            assert_eq!(
                speeds(&bench.octoprint.heat_and_speed()[asked..]),
                Vec::<f64>::new(),
                "{asker:?}: sped up at 244 C"
            );
            bench.octoprint.tools_read(245.0);
        };
        let (answer, ()) = tokio::join!(rising, warming);
        assert_eq!(answer["record"]["outcome"], json!("succeeded"), "{answer}");
        assert_eq!(
            bench.octoprint.heat_and_speed()[asked..],
            [
                HeatOrSpeed::Nozzle { target_c: 250.0 },
                HeatOrSpeed::Speed { percent: 100.0 }
            ],
            "{asker:?}"
        );
    }

    // By an expiring slow-down.
    let bench = Bench::printing(Setup::petg()).await;
    bench
        .operator(
            "set_feedrate_factor",
            json!({ "factor": 0.6, "duration_s": 60 }),
        )
        .await;
    bench.octoprint.tools_read(240.0);
    let asked = bench.octoprint.heat_and_speed().len();
    bench.clock.step(61);
    bench.until_received(asked + 1).await;
    bench.polled(3).await;
    assert_eq!(
        bench.octoprint.heat_and_speed()[asked..],
        [HeatOrSpeed::Nozzle { target_c: 250.0 }],
        "sped up before the nozzle was warm"
    );
    bench.octoprint.tools_read(245.0);
    let received = bench.until_received(asked + 2).await;
    assert_eq!(
        received[asked..],
        [
            HeatOrSpeed::Nozzle { target_c: 250.0 },
            HeatOrSpeed::Speed { percent: 100.0 }
        ]
    );
}

/// With the nozzle still at 240 C when the documented wait passes, a speed
/// rise ends recorded as failed with that wait as its reason, and 100% is
/// never sent, then or later.
#[tokio::test(flavor = "multi_thread")]
async fn a_nozzle_that_does_not_heat_in_time_keeps_the_print_slow() {
    let bench = Bench::printing(Setup::petg()).await;
    speed(&bench, Asker::Operator, 0.6).await;
    bench.octoprint.tools_read(240.0);
    let asked = bench.octoprint.heat_and_speed().len();
    let rising = bench.operator("set_feedrate_factor", json!({ "factor": 1.0 }));
    let waiting = async {
        bench.until_received(asked + 1).await;
        bench.polled(3).await;
        bench.clock.step(HEAT_WAIT_S + 1);
    };
    let (answer, ()) = tokio::join!(rising, waiting);
    assert_eq!(decided(&answer), "accepted", "{answer}");
    let reason = answer["record"]["outcome"]["failed"]["reason"]
        .as_str()
        .unwrap_or_else(|| panic!("the rise is recorded failed: {answer}"))
        .to_owned();
    assert!(
        reason.contains(&format!("{HEAT_WAIT_S} s wait")),
        "{reason}"
    );
    bench.polled(5).await;
    assert_eq!(
        speeds(&bench.octoprint.heat_and_speed()[asked..]),
        Vec::<f64>::new(),
        "100% was sent"
    );
    assert_c(bench.nozzle(), 240.0, "the nozzle was left hot");
}

/// With the agent's 240 C standing, 80% and then 100% leave the nozzle at
/// 240 C, write no record, and say the nozzle stays at 240 C; with the
/// agent's 248 C standing, 80% takes it to 245 C, `lowered`, and 100% back
/// to 248 C, `returned`.
#[tokio::test(flavor = "multi_thread")]
async fn a_speed_change_never_raises_the_nozzle_above_the_agents_lower_target() {
    let bench = Bench::printing(Setup::petg()).await;
    let set = bench
        .agent("set_tool_target_c", json!({ "tool": 0, "target_c": 240.0 }))
        .await;
    assert_eq!(decided(&set), "accepted", "{set}");
    for (asker, factor) in [(Asker::Agent, 0.8), (Asker::Operator, 1.0)] {
        let answer = speed(&bench, asker, factor).await;
        assert_c(bench.nozzle(), 240.0, &format!("{factor}"));
        let sentence = said(&answer);
        assert!(sentence.contains("stays at 240 C"), "{sentence}");
        assert!(answer["nozzle"]["outcome"].is_null(), "{answer}");
    }
    assert_eq!(followed(&bench).await, Vec::<Value>::new());

    let bench = Bench::printing(Setup::petg()).await;
    bench
        .agent("set_tool_target_c", json!({ "tool": 0, "target_c": 248.0 }))
        .await;
    speed(&bench, Asker::Agent, 0.8).await;
    assert_c(bench.nozzle(), 245.0, "the nozzle");
    speed(&bench, Asker::Agent, 1.0).await;
    assert_c(bench.nozzle(), 248.0, "the nozzle");
    let records = followed(&bench).await;
    let outcomes: Vec<&Value> = records
        .iter()
        .map(|record| &record["payload"]["outcome"])
        .collect();
    assert_eq!(outcomes, [&json!("lowered"), &json!("returned")]);
    assert_eq!(records[1]["payload"]["to_c"], json!(248.0));
}

/// At 80% with the agent's temporary 240 C standing: when it expires the
/// nozzle goes to 245 C and 100% takes it to 250 C; when instead a person sets
/// 238 C it stays at 238 C through 60% and 100%, each `left_to_person`; when
/// instead the file sets 230 C it goes to 225 C, and 100% takes it to 230 C.
#[tokio::test(flavor = "multi_thread")]
async fn a_lower_target_the_agent_set_stops_counting_once_it_is_over() {
    // It expires.
    let bench = Bench::printing(Setup::petg()).await;
    the_agents_240_stands_at_80(&bench).await;
    let before = bench.octoprint.heat_and_speed().len();
    bench.clock.step(61);
    let received = bench.until_received(before + 1).await;
    assert_eq!(nozzles(&received[before..]), [245.0]);
    bench.octoprint.tools_read(250.0);
    speed(&bench, Asker::Agent, 1.0).await;
    assert_c(bench.nozzle(), 250.0, "the nozzle");

    // A person sets another.
    let bench = Bench::printing(Setup::petg()).await;
    the_agents_240_stands_at_80(&bench).await;
    let person = bench
        .operator("set_tool_target_c", json!({ "tool": 0, "target_c": 238.0 }))
        .await;
    assert_eq!(decided(&person), "accepted", "{person}");
    for factor in [0.6, 1.0] {
        let answer = speed(&bench, Asker::Agent, factor).await;
        assert_c(bench.nozzle(), 238.0, &format!("{factor}"));
        assert_eq!(answer["nozzle"]["outcome"], json!("left_to_person"));
    }
    let records = followed(&bench).await;
    let last_two: Vec<&Value> = records[records.len() - 2..]
        .iter()
        .map(|record| &record["payload"]["outcome"])
        .collect();
    assert_eq!(
        last_two,
        [&json!("left_to_person"), &json!("left_to_person")]
    );

    // The file sets another.
    let bench = Bench::printing(Setup {
        first_change_c: 230.0,
        ..Setup::petg()
    })
    .await;
    the_agents_240_stands_at_80(&bench).await;
    let before = bench.octoprint.heat_and_speed().len();
    // The printer takes the file's own line as the print reaches it.
    bench.octoprint.targets(230.0, 85.0);
    bench.at(bench.gcode.in_layer(FIRST_CHANGE_LAYER)).await;
    let received = bench.until_received(before + 1).await;
    assert_eq!(nozzles(&received[before..]), [225.0]);
    bench.octoprint.tools_read(230.0);
    speed(&bench, Asker::Agent, 1.0).await;
    assert_c(bench.nozzle(), 230.0, "the nozzle");
}

/// At 80%, the agent sets a temporary 240 C.
async fn the_agents_240_stands_at_80(bench: &Bench) {
    speed(bench, Asker::Agent, 0.8).await;
    let set = bench
        .agent(
            "set_tool_target_c",
            json!({ "tool": 0, "target_c": 240.0, "duration_s": 60 }),
        )
        .await;
    assert_eq!(decided(&set), "accepted", "{set}");
    assert_c(bench.nozzle(), 240.0, "the nozzle");
}

/// A PLA print, a target a person set, and an `M220` sent straight through
/// `OctoPrint` each leave the nozzle alone and record `no_entry`,
/// `left_to_person` and `not_followed`, each with a message saying why.
#[tokio::test(flavor = "multi_thread")]
async fn the_rule_says_why_when_it_leaves_the_nozzle_alone() {
    let bench = Bench::printing(Setup::pla()).await;
    let answer = speed(&bench, Asker::Operator, 0.8).await;
    assert_c(bench.nozzle(), PLA_C, "the nozzle");
    let records = followed(&bench).await;
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0]["payload"]["outcome"], json!("no_entry"));
    let message = records[0]["payload"]["message"]
        .as_str()
        .unwrap_or_default();
    assert!(message.contains("no entry for PLA"), "{message}");
    assert_eq!(said(&answer), message);

    let bench = Bench::printing(Setup::petg()).await;
    bench
        .operator("set_tool_target_c", json!({ "tool": 0, "target_c": 247.0 }))
        .await;
    speed(&bench, Asker::Operator, 0.8).await;
    assert_c(bench.nozzle(), 247.0, "the nozzle");
    let records = followed(&bench).await;
    assert_eq!(records.len(), 1, "{records:?}");
    assert_eq!(records[0]["payload"]["outcome"], json!("left_to_person"));
    let message = records[0]["payload"]["message"]
        .as_str()
        .unwrap_or_default();
    assert!(message.contains("a person set"), "{message}");

    let bench = Bench::printing(Setup::petg()).await;
    bench.sent_by_a_client("M220 S80");
    let records = bench.until("nozzle_followed_speed", 1).await;
    let payload = &records[0]["payload"];
    assert_eq!(payload["outcome"], json!("not_followed"), "{payload}");
    assert_eq!(payload["feedrate_factor"], json!(0.8), "{payload}");
    let message = payload["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("straight through OctoPrint") && message.contains("still at"),
        "{message}"
    );
    assert_c(bench.nozzle(), FILE_C, "the nozzle");
}

/// At 80%, the rule follows the file's nozzle target where the print is and
/// never ahead of it: 245 C up to the first change and nothing on account of
/// it, 230 C once past it and nothing on account of the next, 240 C past the
/// second; back at 100% in each stretch, the nozzle goes to that stretch's own
/// target.
#[tokio::test(flavor = "multi_thread")]
async fn during_a_slow_down_the_rule_follows_the_file_where_the_print_is() {
    let changes = [
        (FIRST_CHANGE_LAYER, FIRST_CHANGE_C),
        (SECOND_CHANGE_LAYER, SECOND_CHANGE_C),
    ];
    for (stretch, file_c) in [FILE_C, FIRST_CHANGE_C, SECOND_CHANGE_C]
        .into_iter()
        .enumerate()
    {
        let bench = Bench::printing(Setup::petg()).await;
        speed(&bench, Asker::Operator, 0.8).await;
        assert_c(bench.nozzle(), 245.0, "the nozzle");
        for (change_layer, change_c) in changes.into_iter().take(stretch) {
            // Short of the change: nothing on its account.
            let before = bench.octoprint.heat_and_speed().len();
            bench.at(bench.gcode.start_of(change_layer)).await;
            assert_eq!(
                bench.octoprint.heat_and_speed()[before..],
                [],
                "sent ahead of layer {change_layer}"
            );
            // The printer takes the file's own line as the print reaches it.
            bench.octoprint.targets(change_c, 85.0);
            bench.at(bench.gcode.in_layer(change_layer)).await;
            let received = bench.until_received(before + 1).await;
            assert_eq!(
                nozzles(&received[before..]),
                [change_c - 5.0],
                "past layer {change_layer}"
            );
        }
        // Short of the next change, nothing on its account either.
        if let Some((next_layer, _)) = changes.get(stretch) {
            let before = bench.octoprint.heat_and_speed().len();
            bench.at(bench.gcode.start_of(*next_layer)).await;
            assert_eq!(
                bench.octoprint.heat_and_speed()[before..],
                [],
                "sent ahead of layer {next_layer}"
            );
        }
        bench.octoprint.tools_read(file_c);
        speed(&bench, Asker::Operator, 1.0).await;
        assert_c(bench.nozzle(), file_c, &format!("stretch {stretch}"));
    }
}

/// The sentence is one sentence, and names each of `named`.
fn one_sentence_naming(sentence: &str, named: &[&str]) {
    assert!(sentence.ends_with('.'), "{sentence}");
    assert_eq!(
        sentence.matches(". ").count(),
        0,
        "more than one sentence: {sentence}"
    );
    for name in named {
        assert!(sentence.contains(name), "{sentence} does not name {name}");
    }
}
