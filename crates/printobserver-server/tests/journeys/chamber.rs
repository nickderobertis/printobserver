//! The chamber and the heatbreak, through the real server and the real
//! `OctoPrint` adapter.
//!
//! The printer is the scripted `OctoPrint` the adapter's `standin` feature
//! compiles: a real HTTP server and a real push socket on a loopback socket,
//! with a printer profile that says whether the printer has a heated chamber.
//! Without one it drops every `M141` it is given — showing `Not sending "M141
//! S35", printer profile has no heated chamber` on its terminal — and its
//! chamber endpoint answers `409`, as `OctoPrint` 1.11.8 does; with one it
//! sends them and shows each going out. The temperature reports it pushes are
//! declared in `support/printer_stop_fixture.rs`, recorded and synthetic alike,
//! each saying which it is.
//!
//! Everything on this side of that socket is the real program: the adapter's
//! terminal reader, the watch, the policy, the store and the API. Time is a
//! clock the journey steps, so a five-minute wait takes no five minutes.
//!
//! What is asserted is what a client observes: the status read, the context
//! read, the history, the turns the agent was handed, the answer to each
//! action, and what the scripted printer received.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use printobserver_core::store::Stores;
use printobserver_core::{Clock, SystemClock};
use printobserver_obico::{ObicoVision, ObicoVisionConfig};
use printobserver_octoprint::OctoPrintPrinter;
use printobserver_octoprint::standin::{JobScript, ScriptedOctoPrint, Terminal};
use printobserver_server::{Ports, Running, Server, ServerConfig};
use printobserver_store_sqlite::SqliteStore;
use printobserver_types::Timestamp;
use printobserver_types::serde_json::{Value, json};
use tempfile::TempDir;

use crate::agent::StandInAgent;
use crate::printer_stop_fixture::{
    ANALYSED_MM, BED_C, FILE, FILE_CHAMBER_TARGET, FILE_CHAMBER_TARGET_C, Gcode,
    HEATBREAK_TARGET_C, NO_CHAMBER_TEMPERATURES, NOZZLE_C, RECORDED_TEMPERATURES, chamber_gcode,
    gcode, temperatures,
};
use crate::world::{OPERATOR, document, presenting, set, write};

/// The operations beside the action vocabulary these journeys drive.
pub const DRIVEN_THERE: [&str; 1] = [printobserver_server::REPORT_FANS];

/// How often these journeys' watch reads the machine.
const POLL: Duration = Duration::from_millis(200);

/// How long a journey waits for what the server should record.
const PATIENCE: Duration = Duration::from_secs(20);

/// A scheduled-check interval no journey reaches unless it says so.
const UNREACHED: Duration = Duration::from_secs(24 * 60 * 60);

/// A scheduled-check interval short enough for a journey to watch checks
/// being recorded.
const OFTEN: Duration = Duration::from_secs(2);

/// How long the job has been printing when a journey starts it, in seconds.
const PRINT_TIME_S: i64 = 3_600;

/// The reason the command a dropped target's warning hands a person carries.
const RESEND_REASON: &str = "OctoPrint dropped the chamber target";

/// A clock the journey steps: the host's own time, plus what has been stepped.
#[derive(Debug, Default)]
struct SteppedClock {
    /// What has been stepped, in seconds.
    stepped_s: AtomicI64,
}

impl SteppedClock {
    /// Step the clock to `seconds` after it started.
    fn to_seconds(&self, seconds: i64) {
        self.stepped_s.store(seconds, Ordering::SeqCst);
    }

    /// What has been stepped, in seconds.
    fn stepped_s(&self) -> i64 {
        self.stepped_s.load(Ordering::SeqCst)
    }
}

impl Clock for SteppedClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
            .plus_seconds(self.stepped_s())
            .expect("a stepped instant is in range")
    }

    fn elapsed(&self) -> Duration {
        SystemClock.elapsed()
            + Duration::from_secs(u64::try_from(self.stepped_s()).unwrap_or_default())
    }
}

/// How a bench is set up.
struct Setup {
    /// Whether the printer profile says the printer has a heated chamber.
    heated: bool,
    /// The file the print prints.
    file: Gcode,
    /// Whether the configuration is one written before this change, granting
    /// no chamber action and bounding no chamber fan.
    before_this_change: bool,
    /// How often scheduled checks come.
    interval: Duration,
}

impl Setup {
    /// A printer with a heated chamber printing a file that sets a chamber
    /// target, under a configuration granting both chamber actions, with no
    /// scheduled check reached.
    fn heated() -> Self {
        Self {
            heated: true,
            file: chamber_gcode(),
            before_this_change: false,
            interval: UNREACHED,
        }
    }

    /// The same printer, whose profile says it has no heated chamber.
    fn unheated() -> Self {
        Self {
            heated: false,
            ..Self::heated()
        }
    }
}

/// A real server watching the scripted `OctoPrint` print the generated file.
struct Bench {
    /// The journey's root, holding the server's state.
    _root: TempDir,
    /// The configuration the server runs under.
    config: ServerConfig,
    /// The scripted printer.
    octoprint: ScriptedOctoPrint,
    /// The clock the server reads.
    clock: Arc<SteppedClock>,
    /// The supervising agent.
    agent: Arc<StandInAgent>,
    /// The server, while it runs.
    server: Running,
    /// The client, presenting the operator's credential.
    client: reqwest::Client,
    /// The print, once the watch adopted it.
    print_id: String,
}

impl Bench {
    /// A server watching the scripted printer print the file, early in it,
    /// with its index built.
    async fn printing(setup: Setup) -> Self {
        let octoprint = ScriptedOctoPrint::start();
        let size = i64::try_from(setup.file.text.len()).expect("a small file");
        let start = setup.file.in_layer(10, 0);
        octoprint.holds_file(FILE, setup.file.text.into_bytes(), ANALYSED_MM);
        octoprint.targets(NOZZLE_C, BED_C);
        octoprint.tools_read(NOZZLE_C);
        octoprint.has_heated_chamber(setup.heated);
        let root = TempDir::new().expect("a journey's own root");
        let mut configured = document(root.path(), &octoprint.base_url());
        set(
            &mut configured,
            "octoprint.api_key",
            toml::Value::String(octoprint.api_key()),
        );
        if setup.before_this_change {
            before_this_change(&mut configured);
        }
        let path = write(root.path(), &configured);
        let mut config = ServerConfig::load(&path).expect("the configuration is accepted");
        config.printer_poll = POLL;
        config.observation_interval = setup.interval;
        let clock = Arc::new(SteppedClock::default());
        let agent = StandInAgent::new();
        let server = boot(&config, &clock, &agent).await;
        let mut bench = Self {
            _root: root,
            config,
            octoprint,
            clock,
            agent,
            server,
            client: presenting(OPERATOR),
            print_id: String::new(),
        };
        bench.connected().await;
        bench.octoprint.reports(
            "Printing",
            JobScript::printing(FILE, size, start, PRINT_TIME_S),
        );
        let started = bench.printer_events("print_started").await;
        bench.print_id = started["print_id"]
            .as_str()
            .expect("the print started")
            .to_owned();
        bench
            .until_context("the print's index to be built", |context| {
                context["slicer"].is_object()
            })
            .await;
        bench
    }

    /// Wait until the push socket is open and its reader has taken it.
    async fn connected(&self) {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while self.octoprint.open_sockets() == 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the push socket never opened"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    /// Wait until the job has been read `reads` more times, so every poll a
    /// defect could act in has run.
    async fn polled(&self, reads: usize) {
        let target = self.octoprint.job_reads() + reads;
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while self.octoprint.job_reads() < target {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the job was read {} of {target} times",
                self.octoprint.job_reads()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Step the clock to `seconds` after the journey began.
    fn at_second(&self, seconds: i64) {
        self.clock.to_seconds(seconds);
    }

    /// One JSON read of the versioned surface.
    async fn get(&self, path: &str) -> Value {
        let response = self
            .client
            .get(format!("{}{path}", self.server.base_url()))
            .send()
            .await
            .expect("the server answers");
        assert!(
            response.status().is_success(),
            "{path}: {}",
            response.status()
        );
        response.json().await.expect("a JSON answer")
    }

    /// The print's status read.
    async fn status(&self) -> Value {
        self.get(&format!("/prints/{}/status", self.print_id)).await
    }

    /// The print's context, as a turn reads it.
    async fn context(&self) -> Value {
        self.get(&format!("/prints/{}/context", self.print_id))
            .await
            .get("context")
            .cloned()
            .expect("the context read carries the context")
    }

    /// Wait until the context reads as `wanted` says, answering it.
    async fn until_context(&self, waiting: &str, wanted: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let context = self.context().await;
            if wanted(&context) {
                return context;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "waited for {waiting}: {context}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Wait until the status read's printer reads as `wanted` says,
    /// answering it.
    async fn until_printer(&self, waiting: &str, wanted: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let printer = self.status().await["printer"].clone();
            if wanted(&printer) {
                return printer;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "waited for {waiting}: {printer}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Push one temperature report, and wait until the status read carries
    /// the chamber at the reading it names.
    async fn reports(&self, chamber_c: f64, heatbreak_c: f64) {
        self.octoprint
            .pushes_logs(&[&temperatures(chamber_c, heatbreak_c)]);
        self.until_printer("the report to be read", |printer| {
            printer["chamber"]["actual_c"]["value"] == json!(chamber_c)
                && printer["heatbreak"]["actual_c"]["value"] == json!(heatbreak_c)
        })
        .await;
    }

    /// The print's events of one kind, oldest first.
    async fn events(&self, kind: &str) -> Vec<Value> {
        let answer = self
            .get(&format!("/prints/{}/history?limit=500", self.print_id))
            .await;
        let mut events: Vec<Value> = answer["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|event| event["kind"] == kind)
            .collect();
        events.reverse();
        events
    }

    /// Wait until the print's history holds `count` events of one kind.
    async fn until(&self, kind: &str, count: usize) -> Vec<Value> {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let found = self.events(kind).await;
            if found.len() >= count {
                return found;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "only {} of {count} `{kind}` were recorded",
                found.len()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Wait until the printer's history holds an event of one kind.
    async fn printer_events(&self, kind: &str) -> Value {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let found = self.get("/history?limit=500").await["events"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .find(|event| event["kind"] == kind);
            if let Some(found) = found {
                return found;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no `{kind}` was recorded"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Wait until the agent has been handed a turn on one event.
    async fn turn_on(&self, event_id: &Value) {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let handed = self
                .agent
                .turns()
                .iter()
                .any(|turn| json!(turn.event.id) == *event_id);
            if handed {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the agent was handed no turn on {event_id}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Ask for one action as the operator, with these fields beside the
    /// reason, answering the answer.
    async fn operator(&self, action: &str, reason: &str, fields: Value) -> Value {
        let mut body = json!({ "reason": reason, "actor": "operator" });
        if let Value::Object(fields) = fields {
            for (key, value) in fields {
                body[key] = value;
            }
        }
        let response = self
            .client
            .post(format!(
                "{}/prints/{}/actions/{action}",
                self.server.base_url(),
                self.print_id
            ))
            .json(&body)
            .send()
            .await
            .expect("the server answers");
        response.json().await.expect("a JSON answer")
    }

    /// Report the chamber's fans as the operator, read `ago_s` seconds ago by
    /// the server's clock, answering the status and the answer.
    async fn reports_fans(&self, ago_s: i64, fans: &Value) -> (reqwest::StatusCode, Value) {
        let read_at = self.clock.now().plus_seconds(-ago_s);
        let mut body = json!({
            "actor": "operator",
            "read_at": read_at.expect("an instant in range"),
        });
        for (name, value) in fans.as_object().expect("the fans are named") {
            body[name] = value.clone();
        }
        let response = self
            .client
            .post(format!("{}/printer/fans", self.server.base_url()))
            .json(&body)
            .send()
            .await
            .expect("the server answers");
        let status = response.status();
        (status, response.json().await.expect("a JSON answer"))
    }

    /// The facts the next turn from now on is handed.
    async fn next_facts(&self) -> Value {
        let handed = self.agent.turns().len();
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            if let Some(turn) = self.agent.turns().get(handed) {
                return json!(turn.facts.as_ref().expect("a turn is handed its facts"));
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the agent was handed no turn"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Run one `printobserver restore-chamber` command as a message hands it
    /// to a person, with the print id, actor and reason it names.
    async fn run_as_given(&self, message: &str) -> Value {
        let command = message
            .split("printobserver restore-chamber ")
            .nth(1)
            .unwrap_or_else(|| panic!("the message gives no command: {message}"));
        let option = |name: &str| {
            command
                .split(&format!("--{name} "))
                .nth(1)
                .and_then(|rest| rest.split_whitespace().next())
                .unwrap_or_else(|| panic!("the command names no --{name}: {command}"))
                .to_owned()
        };
        let reason = command
            .split("--reason \"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap_or_else(|| panic!("the command carries no reason: {command}"));
        assert_eq!(option("print-id"), self.print_id, "{message}");
        assert_eq!(option("actor"), "operator", "{message}");
        self.operator("restore_chamber", reason, json!({})).await
    }

    /// Send the printer a line through `OctoPrint`'s own command endpoint, as
    /// a client other than printobserver does.
    fn sent_by_a_client(&self, line: &str) {
        Terminal::new(self.config.octoprint.clone())
            .send(line)
            .expect("the command endpoint takes the line");
    }

    /// Have the file send its chamber target, which the printer takes, and wait
    /// until it stands for the print.
    async fn file_target_stands(&self) {
        self.octoprint.sends_from_file(&[FILE_CHAMBER_TARGET]);
        self.until_context("the file's target to stand", |context| {
            context["chamber"]["target_sent"] == json!(true)
        })
        .await;
    }

    /// The lines the printer received from the moment given on.
    fn received_since(&self, from: usize) -> Vec<String> {
        self.octoprint.printer_received()[from..].to_vec()
    }
}

/// Start a server over the configuration, the clock and the agent.
async fn boot(
    config: &ServerConfig,
    clock: &Arc<SteppedClock>,
    agent: &Arc<StandInAgent>,
) -> Running {
    let stores = Stores::of(Arc::new(
        SqliteStore::open(&config.state_dir).expect("the store opens"),
    ));
    Server::start_with_clock(
        config.clone(),
        Ports {
            printer: Arc::new(OctoPrintPrinter::new(config.octoprint.clone())),
            stores,
            vision: Arc::new(ObicoVision::new(ObicoVisionConfig::default()).expect("built")),
            agent: Arc::clone(agent) as Arc<dyn printobserver_supervisor_api::SupervisorPort>,
        },
        Arc::clone(clock) as Arc<dyn Clock>,
    )
    .await
    .expect("the server starts")
}

/// The safety tables of a configuration written before this change: no
/// chamber fan bound, and no chamber action granted to anybody.
fn before_this_change(document: &mut toml::Value) {
    let allowed: toml::Value = toml::from_str(
        r#"
feedrate = { min = 0.5, max = 1.5 }
flowrate = { min = 0.9, max = 1.1 }
fan = { min = 0.0, max = 100.0 }
bed_target = { min = 0.0, max = 110.0 }
"tool_target:0" = { min = 0.0, max = 260.0 }
"#,
    )
    .expect("the bounds parse");
    set(document, "safety.allowed", allowed);
    let words = |kinds: &[&str]| {
        toml::Value::Array(
            kinds
                .iter()
                .map(|kind| toml::Value::String((*kind).to_owned()))
                .collect(),
        )
    };
    set(
        document,
        "safety.actions.operator",
        words(&[
            "pause",
            "resume",
            "cancel",
            "start_print",
            "set_feedrate_factor",
            "set_flowrate_factor",
            "set_tool_target_c",
            "set_bed_target_c",
            "set_fan_percent",
            "acknowledge_failure",
            "close_print",
        ]),
    );
    set(
        document,
        "safety.actions.agent",
        words(&["pause", "set_feedrate_factor", "set_fan_percent"]),
    );
    set(
        document,
        "safety.actions.system",
        words(&[
            "set_feedrate_factor",
            "set_flowrate_factor",
            "set_tool_target_c",
            "set_bed_target_c",
            "set_fan_percent",
        ]),
    );
}

/// What an action's answer decided: `accepted`, or the refusal's name.
fn decided(answer: &Value) -> String {
    let decision = &answer["record"]["decision"];
    match (decision.as_str(), &decision["rejected"]) {
        (Some(word), _) => word.to_owned(),
        (None, Value::String(reason)) => reason.clone(),
        (None, Value::Object(reason)) => reason
            .keys()
            .next()
            .cloned()
            .unwrap_or_else(|| panic!("a refusal names its reason: {answer}")),
        _ => panic!("the answer carries no decision: {answer}"),
    }
}

/// The reason an executed action failed for, when it failed.
fn failed_for(answer: &Value) -> Option<String> {
    answer["record"]["outcome"]["failed"]["reason"]
        .as_str()
        .map(str::to_owned)
}

/// The chamber facts a turn reads for one chamber.
fn chamber_facts(
    actual_c: Option<f64>,
    target_c: Option<f64>,
    target_sent: bool,
    fan: &Value,
) -> Value {
    json!({ "actual_c": actual_c, "target_c": target_c, "target_sent": target_sent, "fan": fan })
}

/// The fans running on their own.
fn automatic() -> Value {
    json!({ "mode": "automatic" })
}

/// The fans held at a speed.
fn held_at(percent: f64) -> Value {
    json!({ "mode": "percent", "percent": percent })
}

/// Temperature reports reach the status read, the recorded observation and
/// the agent's facts as the chamber's and heatbreak's reading and target; the
/// facts state a chamber with a target and no reading yet, and one whose
/// reading has gone stale, with every field written and the actual `null`.
#[tokio::test(flavor = "multi_thread")]
async fn temperature_reports_reach_the_status_read_the_observation_and_the_facts() {
    let bench = Bench::printing(Setup {
        interval: OFTEN,
        ..Setup::heated()
    })
    .await;
    bench.octoprint.sends_from_file(&[FILE_CHAMBER_TARGET]);
    // A target and no reading yet: every field written, the actual null.
    let context = bench
        .until_context("the file's target to stand", |context| {
            context["chamber"]["target_c"] == json!(FILE_CHAMBER_TARGET_C)
        })
        .await;
    assert_eq!(
        context["chamber"],
        chamber_facts(None, Some(FILE_CHAMBER_TARGET_C), true, &automatic())
    );
    assert!(context.get("heatbreak").is_none(), "{context}");

    bench.reports(37.25, 41.5).await;
    let printer = bench.status().await["printer"].clone();
    assert_eq!(printer["chamber"]["target_c"]["value"], json!(35.0));
    assert_eq!(printer["heatbreak"]["target_c"]["value"], json!(36.0));
    // The other heaters read as `OctoPrint` reports them.
    assert_eq!(printer["tools"][0]["target_c"]["value"], json!(NOZZLE_C));
    assert_eq!(printer["bed"]["target_c"]["value"], json!(BED_C));

    // Over its target with no report of its fans, which the facts say.
    let mut read = chamber_facts(Some(37.25), Some(35.0), true, &automatic());
    read["fan_speed"] = json!("not known now");
    let heatbreak = json!({ "actual_c": 41.5, "target_c": HEATBREAK_TARGET_C });
    let observed = loop {
        let observed = bench.until(
            "periodic_observation",
            bench.events("periodic_observation").await.len() + 1,
        );
        let observed = observed.await;
        let newest = observed.last().cloned().expect("an observation");
        if newest["payload"]["printer"]["chamber"]["actual_c"]["value"] == json!(37.25) {
            break newest;
        }
    };
    assert_eq!(
        observed["payload"]["printer"]["heatbreak"]["actual_c"]["value"],
        json!(41.5)
    );
    // The facts a turn was handed.
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let handed = bench.agent.turns().iter().any(|turn| {
            turn.facts.as_ref().is_some_and(|facts| {
                facts.get("chamber") == Some(&read) && facts.get("heatbreak") == Some(&heatbreak)
            })
        });
        if handed {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no turn was handed the chamber and heatbreak as read"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Over a minute later the readings are absent from the status read and
    // the observation, and the facts keep every field with the actual null.
    bench.at_second(61);
    let printer = bench
        .until_printer("the readings to go stale", |printer| {
            printer.get("heatbreak").is_none()
        })
        .await;
    assert!(printer["chamber"].get("actual_c").is_none(), "{printer}");
    let seen = bench.events("periodic_observation").await.len();
    let stale = bench.until("periodic_observation", seen + 1).await;
    let newest = &stale.last().expect("an observation")["payload"]["printer"];
    assert!(newest.get("heatbreak").is_none(), "{newest}");
    assert!(newest["chamber"].get("actual_c").is_none(), "{newest}");
    let context = bench.context().await;
    assert_eq!(
        context["chamber"],
        chamber_facts(None, Some(35.0), true, &automatic())
    );
    assert_eq!(
        context["heatbreak"],
        json!({ "actual_c": null, "target_c": HEATBREAK_TARGET_C })
    );
}

/// A report naming neither leaves the chamber and the heatbreak out of the
/// status read and the facts, the other heaters reading as before; and a
/// report 61 seconds old is absent from the status read and the observation.
#[tokio::test(flavor = "multi_thread")]
async fn a_report_naming_neither_and_one_gone_stale_leave_them_absent() {
    let bench = Bench::printing(Setup {
        file: gcode(),
        interval: OFTEN,
        ..Setup::heated()
    })
    .await;
    bench.octoprint.pushes_logs(&[NO_CHAMBER_TEMPERATURES]);
    bench.polled(3).await;
    let printer = bench.status().await["printer"].clone();
    assert!(printer.get("chamber").is_none(), "{printer}");
    assert!(printer.get("heatbreak").is_none(), "{printer}");
    assert_eq!(printer["tools"][0]["target_c"]["value"], json!(NOZZLE_C));
    assert_eq!(printer["bed"]["target_c"]["value"], json!(BED_C));
    let context = bench.context().await;
    assert!(context.get("chamber").is_none(), "{context}");
    assert!(context.get("heatbreak").is_none(), "{context}");

    bench.reports(30.5, 37.0).await;
    bench.at_second(61);
    let printer = bench
        .until_printer("the readings to go stale", |printer| {
            printer.get("chamber").is_none() && printer.get("heatbreak").is_none()
        })
        .await;
    assert_eq!(printer["bed"]["target_c"]["value"], json!(BED_C));
    let seen = bench.events("periodic_observation").await.len();
    let observed = bench.until("periodic_observation", seen + 1).await;
    let newest = &observed.last().expect("an observation")["payload"]["printer"];
    assert!(newest.get("chamber").is_none(), "{newest}");
    assert!(newest.get("heatbreak").is_none(), "{newest}");
    // A chamber the printer has reported, with no target, keeps every field.
    let context = bench.context().await;
    assert_eq!(
        context["chamber"],
        chamber_facts(None, None, false, &automatic())
    );
}

/// The temperature reports recorded from a real print give the chamber and
/// the heatbreak the reading and target their fields carry.
#[tokio::test(flavor = "multi_thread")]
async fn the_recorded_reports_give_the_chamber_and_heatbreak_their_fields() {
    let bench = Bench::printing(Setup {
        file: gcode(),
        ..Setup::heated()
    })
    .await;
    for (line, chamber_c, heatbreak_c, heatbreak_target_c) in RECORDED_TEMPERATURES {
        bench.octoprint.pushes_logs(&[line]);
        let printer = bench
            .until_printer("the recorded report to be read", |printer| {
                printer["chamber"]["actual_c"]["value"] == json!(chamber_c)
            })
            .await;
        assert_eq!(
            printer["heatbreak"]["actual_c"]["value"],
            json!(heatbreak_c),
            "{line}"
        );
        assert_eq!(
            printer["heatbreak"]["target_c"]["value"],
            json!(heatbreak_target_c),
            "{line}"
        );
    }
}

/// A target `OctoPrint` drops is warned about as it is dropped, naming the
/// setting and the whole command that sends it again, and that warning hands
/// the agent a turn before the clock moves; that command fails
/// while the setting is off, sends the target once it is on, and the warning
/// clears once.
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_chamber_target_warns_at_once_and_its_command_sends_it_once_the_setting_is_on() {
    let bench = Bench::printing(Setup::unheated()).await;
    bench.octoprint.sends_from_file(&[FILE_CHAMBER_TARGET]);
    let warned = bench.until("chamber_heat_warning", 1).await.remove(0);
    let payload = &warned["payload"];
    assert_eq!(payload["cause"], json!("target_not_sent"));
    assert_eq!(payload["target_c"], json!(FILE_CHAMBER_TARGET_C));
    assert_eq!(payload["target_sent"], json!(false));
    let message = payload["message"].as_str().expect("a message");
    assert!(message.contains("\"Heated chamber\""), "{message}");
    let command = format!(
        "printobserver restore-chamber --print-id {} --actor operator --reason \
         \"{RESEND_REASON}\"",
        bench.print_id
    );
    assert!(message.contains(&command), "{message}");
    assert!(!message.contains("..."), "{message}");
    assert_eq!(bench.clock.stepped_s(), 0, "warned before the clock moved");
    bench.turn_on(&warned["id"]).await;
    assert_eq!(
        bench.clock.stepped_s(),
        0,
        "the warning itself handed the agent a turn, the clock unmoved"
    );
    let context = bench.context().await;
    assert_eq!(context["heat_warnings"], json!(["target_not_sent"]));
    assert_eq!(context["chamber"]["target_sent"], json!(false));

    let refused = bench.run_as_given(message).await;
    assert_eq!(decided(&refused), "accepted", "{refused}");
    let reason = failed_for(&refused).unwrap_or_else(|| panic!("not failed: {refused}"));
    assert!(reason.contains("heated chamber"), "{reason}");
    assert_eq!(
        refused["record"]["request"]["action"]["reason"],
        json!(RESEND_REASON)
    );
    assert!(bench.octoprint.printer_received().is_empty());

    bench.octoprint.has_heated_chamber(true);
    let sent = bench.run_as_given(message).await;
    assert_eq!(sent["record"]["outcome"], json!("succeeded"), "{sent}");
    assert_eq!(
        sent["record"]["request"]["action"]["reason"],
        json!(RESEND_REASON)
    );
    assert_eq!(
        bench.octoprint.printer_received(),
        vec![FILE_CHAMBER_TARGET.to_owned(), "M106 P3 R".to_owned()]
    );
    let cleared = bench.until("chamber_heat_cleared", 1).await;
    assert_eq!(cleared[0]["payload"]["cause"], json!("target_not_sent"));
    assert!(
        cleared[0]["payload"]["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty()),
        "{cleared:?}"
    );
    bench.polled(3).await;
    assert_eq!(bench.events("chamber_heat_warning").await.len(), 1);
    assert_eq!(bench.events("chamber_heat_cleared").await.len(), 1);
    let context = bench.context().await;
    assert_eq!(context["chamber"]["target_sent"], json!(true));
    assert!(context.get("heat_warnings").is_none(), "{context}");
}

/// A chamber 4 °C and a heatbreak 8 °C over target each warn once after five
/// minutes and not before, each giving the agent a turn, and each clears
/// once.
#[tokio::test(flavor = "multi_thread")]
async fn a_hot_chamber_and_heatbreak_warn_after_five_minutes_and_clear_once() {
    let bench = Bench::printing(Setup::heated()).await;
    bench.file_target_stands().await;
    bench.reports(39.0, 44.0).await;
    bench.at_second(4 * 60);
    bench.reports(39.5, 44.5).await;
    bench.polled(3).await;
    assert!(bench.events("chamber_heat_warning").await.is_empty());

    bench.at_second(5 * 60);
    bench.reports(39.25, 44.25).await;
    let warned = bench.until("chamber_heat_warning", 2).await;
    let causes: Vec<&Value> = warned
        .iter()
        .map(|event| &event["payload"]["cause"])
        .collect();
    assert!(causes.contains(&&json!("chamber_hot")), "{warned:?}");
    assert!(causes.contains(&&json!("heatbreak_hot")), "{warned:?}");
    for event in &warned {
        let message = event["payload"]["message"].as_str().expect("a message");
        assert!(message.contains("5 minutes"), "{message}");
        assert!(!message.contains("never received"), "{message}");
        bench.turn_on(&event["id"]).await;
    }
    bench.at_second(6 * 60);
    bench.reports(40.0, 45.0).await;
    bench.polled(3).await;
    assert_eq!(bench.events("chamber_heat_warning").await.len(), 2);

    bench.at_second(7 * 60);
    bench.reports(36.0, 40.0).await;
    let cleared = bench.until("chamber_heat_cleared", 2).await;
    for event in &cleared {
        assert!(
            event["payload"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("back within")),
            "{event}"
        );
    }
    bench.at_second(8 * 60);
    bench.reports(35.5, 39.5).await;
    bench.polled(3).await;
    assert_eq!(bench.events("chamber_heat_warning").await.len(), 2);
    assert_eq!(bench.events("chamber_heat_cleared").await.len(), 2);
}

/// A chamber 4 °C over a target `OctoPrint` dropped is warned about as hot
/// all the same, its message saying the printer never received the target
/// and giving the command that sends it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_chamber_over_a_dropped_target_warns_hot_saying_the_printer_never_received_it() {
    let bench = Bench::printing(Setup::unheated()).await;
    bench.octoprint.sends_from_file(&[FILE_CHAMBER_TARGET]);
    bench.until("chamber_heat_warning", 1).await;
    bench.reports(39.5, 37.0).await;
    bench.at_second(5 * 60);
    bench.reports(39.5, 37.0).await;
    let warned = bench.until("chamber_heat_warning", 2).await;
    let hot = warned
        .iter()
        .find(|event| event["payload"]["cause"] == json!("chamber_hot"))
        .unwrap_or_else(|| panic!("no chamber_hot: {warned:?}"));
    assert_eq!(hot["payload"]["target_sent"], json!(false));
    let message = hot["payload"]["message"].as_str().expect("a message");
    assert!(message.contains("never received"), "{message}");
    assert!(
        message.contains(&format!(
            "printobserver restore-chamber --print-id {} --actor operator --reason \
             \"{RESEND_REASON}\"",
            bench.print_id
        )),
        "{message}"
    );
    bench.turn_on(&hot["id"]).await;
}

/// A print nobody set a chamber target for never warns that its chamber is
/// hot, however warm it reads.
#[tokio::test(flavor = "multi_thread")]
async fn a_print_nobody_set_a_chamber_target_for_never_warns_hot() {
    let bench = Bench::printing(Setup {
        file: gcode(),
        ..Setup::heated()
    })
    .await;
    bench.reports(45.0, 37.0).await;
    bench.at_second(6 * 60);
    bench.reports(46.0, 37.5).await;
    bench.polled(3).await;
    assert!(bench.events("chamber_heat_warning").await.is_empty());
}

/// Restoring a chamber nobody changed sends the file's target and hands the
/// fans back to the firmware.
#[tokio::test(flavor = "multi_thread")]
async fn restoring_sends_the_files_target_with_automatic_fans() {
    let bench = Bench::printing(Setup::heated()).await;
    bench.file_target_stands().await;
    let from = bench.octoprint.printer_received().len();
    let answer = bench
        .operator("restore_chamber", "the chamber ran hot", json!({}))
        .await;
    assert_eq!(answer["record"]["outcome"], json!("succeeded"), "{answer}");
    assert_eq!(
        bench.received_since(from),
        vec![FILE_CHAMBER_TARGET.to_owned(), "M106 P3 R".to_owned()]
    );
}

/// Restoring a chamber a person set through `OctoPrint` after the file sends
/// that person's own target and fan speed.
#[tokio::test(flavor = "multi_thread")]
async fn restoring_sends_a_persons_own_target_and_fan_speed() {
    let bench = Bench::printing(Setup::heated()).await;
    bench.octoprint.sends_from_file(&[FILE_CHAMBER_TARGET]);
    bench.sent_by_a_client("M141 S40");
    bench.sent_by_a_client("M106 P3 S102");
    bench
        .until_context("the person's own settings to stand", |context| {
            context["chamber"]["target_c"] == json!(40.0)
                && context["chamber"]["fan"] == held_at(40.0)
        })
        .await;
    let from = bench.octoprint.printer_received().len();
    let answer = bench
        .operator("restore_chamber", "the chamber ran hot", json!({}))
        .await;
    assert_eq!(answer["record"]["outcome"], json!("succeeded"), "{answer}");
    assert_eq!(
        bench.received_since(from),
        vec!["M141 S40".to_owned(), "M106 P3 S102".to_owned()]
    );
}

/// A chamber fan speed is sent and recorded as executed, refused outside its
/// bounds, and at its expiry puts back the mode that stood before it —
/// automatic, or the speed held before.
#[tokio::test(flavor = "multi_thread")]
async fn a_chamber_fan_speed_is_sent_bounded_and_put_back_at_expiry() {
    let bench = Bench::printing(Setup::heated()).await;
    bench.file_target_stands().await;
    let set = bench
        .operator(
            "set_chamber_fan",
            "the chamber runs hot",
            json!({ "percent": 40.0, "duration_s": 60 }),
        )
        .await;
    assert_eq!(set["record"]["outcome"], json!("succeeded"), "{set}");
    assert_eq!(bench.received_since(1), vec!["M106 P3 S102".to_owned()]);
    let executed = bench.until("action_executed", 1).await;
    assert_eq!(executed[0]["payload"]["action_id"], set["record"]["id"]);
    assert_eq!(bench.context().await["chamber"]["fan"], held_at(40.0));

    let refused = bench
        .operator(
            "set_chamber_fan",
            "the chamber runs hot",
            json!({ "percent": 150.0 }),
        )
        .await;
    assert_eq!(decided(&refused), "out_of_bounds", "{refused}");

    bench.at_second(2 * 60);
    let expired = bench.until("intervention_expired", 1).await;
    assert_eq!(expired[0]["payload"]["outcome"], json!("restored"));
    assert_eq!(
        bench.received_since(1),
        vec!["M106 P3 S102".to_owned(), "M106 P3 R".to_owned()]
    );
    bench
        .until_context("the fans to run on their own again", |context| {
            context["chamber"]["fan"] == automatic()
        })
        .await;

    // A speed held before a bounded one is the one put back.
    let held = bench
        .operator(
            "set_chamber_fan",
            "the chamber runs hot",
            json!({ "percent": 30.0 }),
        )
        .await;
    assert_eq!(held["record"]["outcome"], json!("succeeded"), "{held}");
    let bounded = bench
        .operator(
            "set_chamber_fan",
            "the chamber runs hotter",
            json!({ "percent": 60.0, "duration_s": 60 }),
        )
        .await;
    assert_eq!(
        bounded["record"]["outcome"],
        json!("succeeded"),
        "{bounded}"
    );
    bench.at_second(4 * 60);
    bench.until("intervention_expired", 2).await;
    assert_eq!(
        bench.received_since(3),
        vec![
            "M106 P3 S77".to_owned(),
            "M106 P3 S153".to_owned(),
            "M106 P3 S77".to_owned()
        ]
    );
}

/// A chamber fan speed `OctoPrint` takes and its terminal then shows dropped
/// is recorded as failed with the reason, never as executed, and the fans run
/// as they did.
#[tokio::test(flavor = "multi_thread")]
async fn a_chamber_fan_speed_the_terminal_shows_dropped_is_recorded_failed() {
    let bench = Bench::printing(Setup::heated()).await;
    bench.file_target_stands().await;
    bench
        .octoprint
        .drops_commands("M106 P3", "the printer is not taking commands");
    let answer = bench
        .operator(
            "set_chamber_fan",
            "the chamber runs hot",
            json!({ "percent": 40.0 }),
        )
        .await;
    assert_eq!(decided(&answer), "accepted", "{answer}");
    let reason = failed_for(&answer).unwrap_or_else(|| panic!("not failed: {answer}"));
    assert!(
        reason.contains("the printer is not taking commands"),
        "{reason}"
    );
    assert_eq!(
        bench.octoprint.printer_received(),
        vec![FILE_CHAMBER_TARGET.to_owned()]
    );
    bench.polled(2).await;
    assert!(bench.events("action_executed").await.is_empty());
    assert_eq!(bench.context().await["chamber"]["fan"], automatic());
}

/// A configuration written before this change still loads, and refuses both
/// chamber actions to an actor it grants neither, sending nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_configuration_written_before_this_change_loads_and_refuses_both() {
    let bench = Bench::printing(Setup {
        before_this_change: true,
        ..Setup::heated()
    })
    .await;
    let restore = bench
        .operator("restore_chamber", "the chamber ran hot", json!({}))
        .await;
    assert_eq!(decided(&restore), "actor_may_not_request", "{restore}");
    let fan = bench
        .operator(
            "set_chamber_fan",
            "the chamber runs hot",
            json!({ "percent": 40.0 }),
        )
        .await;
    assert_eq!(decided(&fan), "actor_may_not_request", "{fan}");
    assert!(bench.octoprint.printer_received().is_empty());
}

/// What the chamber's fans read while the filtration fan cools alone.
fn filtration_alone() -> Value {
    json!({
        "chamber_1_percent": 0.0, "chamber_1_rpm": 0.0,
        "chamber_2_percent": 0.0, "chamber_2_rpm": 0.0,
        "filtration_percent": 55.0, "filtration_rpm": 1800.0,
    })
}

/// A report of the chamber's fans is in the context, field for field, and in
/// the facts a turn is handed, in short. Once it is over a minute old it is
/// gone from both. It writes no event.
#[tokio::test(flavor = "multi_thread")]
async fn a_fan_report_is_shown_while_it_is_fresh_and_gone_once_it_is_not() {
    let bench = Bench::printing(Setup {
        interval: OFTEN,
        ..Setup::heated()
    })
    .await;
    assert!(bench.context().await.get("printer_fans").is_none());

    let (status, answer) = bench.reports_fans(5, &filtration_alone()).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    assert_eq!(bench.context().await["printer_fans"], answer);
    for (field, value) in filtration_alone().as_object().expect("the fans") {
        assert_eq!(answer[field], *value, "{answer}");
    }
    assert_eq!(
        bench.next_facts().await["printer_fans"],
        json!("chamber_1 off, chamber_2 off, filtration 1800 rpm")
    );
    let events = bench.get("/history?limit=500").await.to_string();
    assert!(!events.contains("filtration"), "{events}");

    // An older reading handed over late replaces nothing.
    let late = json!({ "filtration_percent": 10.0, "filtration_rpm": 300.0 });
    let (status, newest) = bench.reports_fans(40, &late).await;
    assert_eq!((status, &newest), (reqwest::StatusCode::OK, &answer));

    bench.at_second(61);
    assert!(bench.context().await.get("printer_fans").is_none());
    // The turn being handed over as the clock stepped may still carry it.
    bench.next_facts().await;
    let facts = bench.next_facts().await;
    assert!(facts.get("printer_fans").is_none(), "{facts}");
}

/// The facts a turn is handed say the fans' speed is not known while the
/// chamber reads over its target and no fresh report of them stands: before
/// any, and again once one has expired. A fresh report, or a chamber at its
/// target, leaves it unsaid, and the context never says it.
#[tokio::test(flavor = "multi_thread")]
async fn the_facts_say_a_hot_chambers_fan_speed_is_not_known_without_a_fresh_report() {
    let bench = Bench::printing(Setup {
        interval: OFTEN,
        ..Setup::heated()
    })
    .await;
    bench.file_target_stands().await;
    // The turn being handed over as a reading lands may still carry the last.
    let said = async || {
        bench.next_facts().await;
        let facts = bench.next_facts().await;
        assert!(facts["chamber"].is_object(), "{facts}");
        facts["chamber"].get("fan_speed").cloned()
    };
    bench.reports(35.0, 45.0).await;
    assert_eq!(said().await, None);

    bench.reports(41.5, 45.0).await;
    assert_eq!(said().await, Some(json!("not known now")));
    let context = bench.context().await;
    assert!(context["chamber"].get("fan_speed").is_none(), "{context}");

    let (status, answer) = bench.reports_fans(0, &filtration_alone()).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    assert_eq!(said().await, None);

    bench.at_second(61);
    bench.reports(41.0, 45.0).await;
    assert_eq!(said().await, Some(json!("not known now")));
}

/// A fan given power that reports no speed is named as not turning in the
/// facts a turn is handed, and a fan given none is not.
#[tokio::test(flavor = "multi_thread")]
async fn a_fan_given_power_that_does_not_turn_is_named_in_the_facts() {
    let bench = Bench::printing(Setup {
        interval: OFTEN,
        ..Setup::heated()
    })
    .await;
    let read = json!({
        "chamber_1_percent": 40.0, "chamber_1_rpm": 0.0,
        "chamber_2_percent": 0.0, "chamber_2_rpm": 0.0,
    });
    let (status, answer) = bench.reports_fans(0, &read).await;
    assert_eq!(status, reqwest::StatusCode::OK, "{answer}");
    assert_eq!(
        bench.next_facts().await["printer_fans"],
        json!("chamber_1 40% NOT TURNING, chamber_2 off")
    );
}

/// A report read over a minute ago or in the future, one giving half a fan's
/// reading, one out of range, one naming no fan and one with a field that is
/// not a fan's are each refused saying why, and none is shown.
#[tokio::test(flavor = "multi_thread")]
async fn a_fan_report_that_cannot_be_shown_is_refused_saying_why() {
    let bench = Bench::printing(Setup::heated()).await;
    let whole = json!({ "filtration_percent": 55.0, "filtration_rpm": 1800.0 });
    for (ago_s, fans, said) in [
        (62, whole.clone(), "over 60 seconds old"),
        (-30, whole, "later than this server's clock"),
        (0, json!({ "chamber_1_percent": 40.0 }), "`chamber_1_rpm`"),
        (0, json!({ "chamber_2_rpm": 900.0 }), "`chamber_2_percent`"),
        (
            0,
            json!({ "chamber_1_percent": 101.0, "chamber_1_rpm": 900.0 }),
            "0 to 100",
        ),
        (
            0,
            json!({ "filtration_percent": 55.0, "filtration_rpm": -1.0 }),
            "0 or more",
        ),
        (0, json!({}), "at least one fan"),
        (0, json!({ "chamber_3_percent": 40.0 }), "chamber_3_percent"),
    ] {
        let (status, answer) = bench.reports_fans(ago_s, &fans).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{fans}: {answer}");
        let error = answer["error"].as_str().unwrap_or_default();
        assert!(error.contains(said), "{fans}: {error}");
        assert!(bench.context().await.get("printer_fans").is_none());
    }
}
