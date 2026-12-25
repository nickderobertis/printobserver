//! A print the printer stopped by itself, through the real server and the
//! real `OctoPrint` adapter.
//!
//! The printer is the scripted `OctoPrint` the adapter's `standin` feature
//! compiles: a real HTTP server and a real push socket on a loopback socket.
//! It holds a generated file and pushes the terminal lines the firmware prints,
//! all of them synthetic and all declared in `support/printer_stop_fixture.rs`.
//! Everything on this side of that socket is the real program: the adapter's
//! terminal reader, the watch, the policy, the store and the API. Time is a
//! clock the journey steps, so a 25-minute wait takes no 25 minutes.
//!
//! Where a journey needs the printer to behave like one stopped at its own
//! screen, [`Bench`] drives the stand-in firmware of
//! `support/stalling_firmware.rs` behind the scripted `OctoPrint`: it is handed
//! what `OctoPrint` was sent and publishes what it then reports. It queues what
//! it is sent behind its stall screen, drops the nozzle target to 0 C at its
//! heater timeout, and on Continue puts the target back and heats up before it
//! moves. It records each move it makes with the nozzle's reading and target.
//!
//! The event log is the durable store's behind `support/held_events.rs`,
//! which passes every write through but those a journey tells it to refuse,
//! so a journey can have one stop's record fail to be written and watch the
//! running server write it once the store takes it again.
//!
//! What is asserted is what a client observes: the history, the status and
//! context reads, the answer to each action, and what the scripted `OctoPrint`
//! was sent.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use printobserver_core::store::Stores;
use printobserver_core::{Clock, SystemClock};
use printobserver_obico::{ObicoVision, ObicoVisionConfig};
use printobserver_octoprint::OctoPrintPrinter;
use printobserver_octoprint::standin::{JobScript, ScriptedOctoPrint};
use printobserver_server::{Ports, Running, Server, ServerConfig};
use printobserver_store_sqlite::SqliteStore;
use printobserver_types::Timestamp;
use printobserver_types::serde_json::{Value, json};
use tempfile::TempDir;

use crate::agent::StandInAgent;
use crate::held_events::HeldEvents;
use crate::printer_stop_fixture::{
    ANALYSED_MM, BED_C, BUSY_PAUSED_FOR_USER, BUSY_PROCESSING, FILE, Gcode, HOST_PAUSE,
    HOST_PAUSED, HOST_RESUME, NOZZLE_C, PARKED, PLANNED_CHANGE_LAYER, STALL, STALL_LAYER,
    UNPLANNED_LAYER, gcode, z_of,
};
use crate::stalling_firmware::{Firmware, MOVE_BYTES, Phase, Sent};
use crate::world::{OPERATOR, SECRET, document, failure_alert, presenting, set, write};

/// How often these journeys' watch reads the machine.
const POLL: Duration = Duration::from_millis(200);

/// How long a journey waits for what the server should record.
const PATIENCE: Duration = Duration::from_secs(20);

/// A scheduled-check interval no journey reaches unless it says so.
const UNREACHED: Duration = Duration::from_secs(24 * 60 * 60);

/// How long the job has been printing when a journey starts it, in seconds.
const PRINT_TIME_S: i64 = 3_600;

/// The `Obico` print every alert is about.
const OBICO_PRINT: i64 = 4211;

/// The message a stall at layer 138 is recorded with, word for word.
const STALL_MESSAGE: &str = "The printer stopped itself: its extruder motor stalled at layer \
     138 (Z 19.00 mm). It is parked and waiting at its screen. Purge there until plastic flows \
     cleanly, clear the strings off the part, then press Continue.";

/// A clock the journey steps: the host's own time, plus what has been stepped.
#[derive(Debug, Default)]
pub(crate) struct SteppedClock {
    /// What has been stepped, in seconds.
    stepped_s: AtomicI64,
    /// What [`Clock::elapsed`] answers while a journey holds it still.
    held_still: Mutex<Option<Duration>>,
}

impl SteppedClock {
    /// Step the clock to `minutes` after it started.
    fn to_minutes(&self, minutes: i64) {
        self.to_seconds(minutes * 60);
    }

    /// Step the clock to `seconds` after it started.
    pub(crate) fn to_seconds(&self, seconds: i64) {
        self.stepped_s.store(seconds, Ordering::SeqCst);
    }

    /// Let no time pass on [`Clock::elapsed`] until [`Self::runs`]: what the
    /// server measures there comes out at nothing, however slow the host.
    fn holds_still(&self) {
        let now = self.elapsed();
        *self.held_still.lock().expect("the clock is not poisoned") = Some(now);
    }

    /// Let time pass on [`Clock::elapsed`] again.
    fn runs(&self) {
        *self.held_still.lock().expect("the clock is not poisoned") = None;
    }

    /// What has been stepped, in seconds.
    pub(crate) fn stepped_s(&self) -> i64 {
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
        if let Some(held) = *self.held_still.lock().expect("the clock is not poisoned") {
            return held;
        }
        SystemClock.elapsed()
            + Duration::from_secs(u64::try_from(self.stepped_s()).unwrap_or_default())
    }
}

/// A real server watching the scripted `OctoPrint` print the generated file.
pub(crate) struct Bench {
    /// The journey's root, holding the server's state.
    _root: TempDir,
    /// The configuration the server runs under.
    config: ServerConfig,
    /// The scripted printer.
    pub(crate) octoprint: ScriptedOctoPrint,
    /// The clock the server reads.
    pub(crate) clock: Arc<SteppedClock>,
    /// The supervising agent.
    pub(crate) agent: Arc<StandInAgent>,
    /// The server, while it runs.
    server: Option<Running>,
    /// The event log between the server and the durable store.
    pub(crate) held: Arc<HeldEvents>,
    /// The client, presenting the operator's credential.
    client: reqwest::Client,
    /// The file being printed.
    pub(crate) gcode: Gcode,
    /// The print, once the watch adopted it.
    pub(crate) print_id: String,
    /// `OctoPrint`'s word for the job's state, and the file position.
    job: Mutex<(String, i64)>,
    /// The firmware behind the scripted `OctoPrint`, for the journeys that
    /// drive it.
    firmware: Mutex<Firmware>,
}

impl Bench {
    /// A server watching the scripted printer print the generated file, early
    /// in it, with its index built; scheduled checks come every `interval`.
    pub(crate) async fn printing(interval: Duration) -> Self {
        Self::printing_with(interval, |_| {}).await
    }

    /// [`Self::printing`], under a configuration `configure` has changed.
    pub(crate) async fn printing_with(
        interval: Duration,
        configure: impl FnOnce(&mut toml::Value),
    ) -> Self {
        let octoprint = ScriptedOctoPrint::start();
        let gcode = gcode();
        octoprint.holds_file(FILE, gcode.text.clone().into_bytes(), ANALYSED_MM);
        octoprint.targets(NOZZLE_C, BED_C);
        octoprint.tools_read(NOZZLE_C);
        let root = TempDir::new().expect("a journey's own root");
        let mut configured = document(root.path(), &octoprint.base_url());
        set(
            &mut configured,
            "octoprint.api_key",
            toml::Value::String(octoprint.api_key()),
        );
        configure(&mut configured);
        let path = write(root.path(), &configured);
        let mut config = ServerConfig::load(&path).expect("the configuration is accepted");
        config.printer_poll = POLL;
        config.observation_interval = interval;
        let clock = Arc::new(SteppedClock::default());
        let agent = StandInAgent::new();
        let (server, held) = boot(&config, &clock, &agent).await;
        let mut bench = Self {
            _root: root,
            config,
            octoprint,
            clock,
            agent,
            server: Some(server),
            held,
            client: presenting(OPERATOR),
            gcode,
            print_id: String::new(),
            job: Mutex::new(("Printing".to_owned(), 0)),
            firmware: Mutex::new(Firmware::printing(0, NOZZLE_C)),
        };
        bench.connected().await;
        let start = bench.gcode.in_layer(10, 0);
        bench.reports("Printing", start);
        let started = bench.printer_events("print_started", 1).await;
        bench.print_id = started[0]["print_id"]
            .as_str()
            .expect("the print started")
            .to_owned();
        let context = bench
            .get(&format!("/prints/{}/context", bench.print_id))
            .await;
        assert!(
            context["context"]["slicer"].is_object(),
            "the print's index was not built: {context}"
        );
        bench
    }

    pub(crate) fn server(&self) -> &Running {
        self.server.as_ref().expect("the server is running")
    }

    /// Stop the server and start another over the same state, the same
    /// printer and the same clock.
    pub(crate) async fn restart(&mut self) {
        if let Some(server) = self.server.take() {
            server.stop().await;
        }
        let (server, held) = boot(&self.config, &self.clock, &self.agent).await;
        self.server = Some(server);
        self.held = held;
        self.connected().await;
    }

    /// Wait until the push socket is open and its reader has taken it.
    pub(crate) async fn connected(&self) {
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

    /// Have `OctoPrint` report the job in this state at this file position.
    pub(crate) fn reports(&self, state: &str, at: i64) {
        *self.job.lock().expect("the job is not poisoned") = (state.to_owned(), at);
        self.firmware().position = at;
        let mut job = JobScript::printing(FILE, self.gcode.size(), at, PRINT_TIME_S);
        state.clone_into(&mut job.state);
        self.octoprint.reports(state, job);
    }

    /// Have the job reach this file position, in the state it is in.
    pub(crate) fn at(&self, at: i64) {
        let state = self.job.lock().expect("the job is not poisoned").0.clone();
        self.reports(&state, at);
    }

    /// Have the job go to this state, where it is.
    pub(crate) fn state(&self, state: &str) {
        let at = self.position();
        self.reports(state, at);
    }

    /// Where the job is in the file.
    pub(crate) fn position(&self) -> i64 {
        self.job.lock().expect("the job is not poisoned").1
    }

    /// Wait until the job has been read `reads` more times, so every poll a
    /// defect could act in has run.
    pub(crate) async fn polled(&self, reads: usize) {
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

    /// Step the clock to `minutes` after the journey began, and let the watch
    /// read the machine at that time.
    ///
    /// Two reads come first, at the time it is now: a poll that read the
    /// machine before the journey's last change to it could otherwise read
    /// the stepped clock and act on what the machine no longer reports. The
    /// second of them belongs to a poll begun after the first, so whatever
    /// the step makes due is decided on the machine as the journey left it.
    pub(crate) async fn at_minute(&self, minutes: i64) {
        self.polled(2).await;
        self.clock.to_minutes(minutes);
        self.polled(3).await;
    }

    /// One JSON read of the versioned surface.
    pub(crate) async fn get(&self, path: &str) -> Value {
        let response = self
            .client
            .get(format!("{}{path}", self.server().base_url()))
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

    /// The print's events of one kind, oldest first.
    pub(crate) async fn events(&self, kind: &str) -> Vec<Value> {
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
    pub(crate) async fn until(&self, kind: &str, count: usize) -> Vec<Value> {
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

    /// Wait until the printer's history holds `count` events of one kind.
    pub(crate) async fn printer_events(&self, kind: &str, count: usize) -> Vec<Value> {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let found: Vec<Value> = self.get("/history?limit=500").await["events"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|event| event["kind"] == kind)
                .collect();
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

    /// How many events of each printer-stop kind the print's history holds.
    pub(crate) async fn stop_counts(&self) -> [usize; 3] {
        [
            self.events("printer_stop_reached").await.len(),
            self.events("printer_stop_waiting").await.len(),
            self.events("printer_stop_ended").await.len(),
        ]
    }

    /// The printer stop the status read answers.
    pub(crate) async fn status_stop(&self) -> Value {
        self.get(&format!("/prints/{}/status", self.print_id))
            .await
            .get("printer_stop")
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// Ask for one action as `client`, with this body, answering the answer.
    pub(crate) async fn ask(&self, client: &reqwest::Client, action: &str, body: &Value) -> Value {
        let response = client
            .post(format!(
                "{}/prints/{}/actions/{action}",
                self.server().base_url(),
                self.print_id
            ))
            .json(body)
            .send()
            .await
            .expect("the server answers");
        response.json().await.expect("a JSON answer")
    }

    /// Ask for one action as the operator, with these fields beside the reason.
    pub(crate) async fn operator(&self, action: &str, fields: Value) -> Value {
        let mut body = json!({ "reason": "the operator asked for it", "actor": "operator" });
        merge(&mut body, fields);
        self.ask(&self.client, action, &body).await
    }

    /// Ask for one action as the agent, from inside a turn an alert gave it.
    pub(crate) async fn as_agent(&self, action: &str, fields: Value) -> Value {
        self.agent.hold_turns();
        let issued = self.agent.passes().len();
        self.alert().await;
        let pass = self
            .agent
            .issued(issued + 1)
            .await
            .pop()
            .expect("the alert's turn was issued a pass");
        let mut body = json!({
            "reason": "the agent asked for it",
            "actor": { "agent": { "session_name": pass.session_name } },
        });
        merge(&mut body, fields);
        let answer = self.ask(&presenting(&pass.credential), action, &body).await;
        self.agent.release_turns();
        answer
    }

    /// When the job started, as `Obico` reports it.
    pub(crate) fn job_started(&self) -> i64 {
        printobserver_core::unix_seconds(self.clock.now()) - PRINT_TIME_S
    }

    /// Post one body to the ingress, as `Obico`'s plugin posts it.
    pub(crate) async fn post(&self, body: &Value) {
        let status = reqwest::Client::new()
            .post(format!("{}?token={SECRET}", self.server().ingress_url()))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body.to_string())
            .send()
            .await
            .expect("the ingress answers")
            .status();
        assert_eq!(status, reqwest::StatusCode::ACCEPTED);
    }

    /// Post one body to the ingress and wait until the server has handled it.
    pub(crate) async fn ingress(&self, body: &Value) {
        let mut completions = self.server().completions();
        self.post(body).await;
        completions.changed().await.expect("the handling finishes");
    }

    /// `Obico`'s failure alert about this print, posted without waiting for
    /// its handling: that handling is the turn it gives, which a journey holds
    /// open to act from inside it.
    pub(crate) async fn alert(&self) {
        let mut alert = failure_alert(OBICO_PRINT, "http://127.0.0.1:1/frame.jpg");
        alert["event"]["print_paused"] = json!(false);
        alert["print"]["filename"] = json!(FILE);
        alert["print"]["started_at"] = json!(self.job_started());
        self.post(&alert).await;
    }

    /// `Obico`'s filament-change notification about this print.
    pub(crate) async fn filament_change(&self) {
        self.ingress(&json!({
            "event": { "type": "FilamentChange", "is_warning": false, "print_paused": false },
            "printer": { "id": 17, "name": "Prusa MK4" },
            "print": {
                "id": OBICO_PRINT,
                "filename": FILE,
                "started_at": self.job_started(),
                "ended_at": "",
            },
            "img_url": "http://127.0.0.1:1/frame.jpg",
        }))
        .await;
    }

    /// The extruder stalls with the job at `at`: the firmware takes what it
    /// was sent and had not run yet behind its screen, prints the stall, then
    /// says it waits for a person, and reports the parked head.
    pub(crate) async fn stalls_at(&self, at: i64) -> Value {
        self.at(at);
        self.polled(2).await;
        {
            let mut firmware = self.firmware();
            self.hands_on(&mut firmware);
            firmware.stalls();
        }
        self.octoprint
            .pushes_logs(&[STALL, BUSY_PAUSED_FOR_USER, PARKED]);
        self.until("printer_stop_reached", 1).await.remove(0)
    }

    /// The extruder stalls again, at `at`, after an earlier stop ended.
    pub(crate) async fn stalls_second_time(&self, at: i64) -> Value {
        self.at(at);
        self.polled(2).await;
        self.octoprint
            .pushes_logs(&[STALL, BUSY_PAUSED_FOR_USER, PARKED]);
        self.until("printer_stop_reached", 2).await.remove(1)
    }

    /// The firmware behind the scripted `OctoPrint`.
    pub(crate) fn firmware(&self) -> MutexGuard<'_, Firmware> {
        self.firmware.lock().expect("the firmware is not poisoned")
    }

    /// Hand the firmware everything `OctoPrint` passed on since it last looked.
    pub(crate) fn hands_on(&self, firmware: &mut Firmware) {
        firmware.receives(
            &self.octoprint.job_requests(),
            self.octoprint.tool_target_requests(),
            self.octoprint
                .tool_targets()
                .first()
                .copied()
                .unwrap_or_default(),
            &self.octoprint.commands(),
        );
    }

    /// Have `OctoPrint` report what the firmware is doing, and let the watch
    /// read it.
    pub(crate) async fn publishes(&self) {
        let (state, at, target_c, nozzle_c) = {
            let firmware = self.firmware();
            (
                firmware.octoprint_state(),
                firmware.position,
                firmware.target_c,
                firmware.nozzle_c,
            )
        };
        self.reports(state, at);
        self.octoprint.targets(target_c, BED_C);
        self.octoprint.tools_read(nozzle_c);
        self.polled(2).await;
    }

    /// The firmware takes what it was sent, and `OctoPrint` reports it.
    pub(crate) async fn firmware_takes(&self) {
        {
            let mut firmware = self.firmware();
            self.hands_on(&mut firmware);
        }
        self.publishes().await;
    }

    /// The firmware takes what it was sent and runs one step of its own time.
    pub(crate) async fn firmware_steps(&self) {
        let resumed = {
            let mut firmware = self.firmware();
            self.hands_on(&mut firmware);
            let heating = matches!(firmware.phase, Phase::Reheating(_));
            firmware.steps();
            heating && !matches!(firmware.phase, Phase::Reheating(_))
        };
        // It tells its host so once it is warm and printing again, whichever
        // pause it leaves.
        if resumed {
            self.octoprint.pushes_logs(&[HOST_RESUME]);
        }
        self.publishes().await;
    }

    /// The printer's heater timeout: it drops the nozzle target to 0 C, and
    /// the nozzle cools.
    pub(crate) async fn heater_times_out(&self) {
        self.firmware().heater_times_out();
        self.publishes().await;
    }

    /// A person presses Continue at the printer's stall screen.
    pub(crate) async fn continue_pressed(&self) {
        {
            let mut firmware = self.firmware();
            self.hands_on(&mut firmware);
            firmware.continue_pressed();
        }
        self.publishes().await;
    }

    /// Step the firmware until it has warmed up, asserting at every step that
    /// the job has not moved, that the nozzle only warms, and that the stop
    /// is still open, held by `held_by`; answer how many steps it took.
    pub(crate) async fn warms_up(&self, held_by: &str) -> usize {
        let at = self.position();
        let mut steps = 0;
        let mut was_c = self.firmware().nozzle_c;
        while matches!(self.firmware().phase, Phase::Reheating(_)) {
            let [reached, _, ended] = self.stop_counts().await;
            assert_eq!(
                (reached, ended),
                (1, 0),
                "the stop closed while the nozzle warmed"
            );
            assert_eq!(self.status_stop().await["held_by"], json!(held_by));
            self.firmware_steps().await;
            steps += 1;
            assert!(steps <= 20, "the firmware never warmed up");
            let firmware = self.firmware();
            assert_eq!(
                firmware.position, at,
                "the job moved while the nozzle warmed"
            );
            assert!(firmware.nozzle_c > was_c, "the nozzle did not warm");
            assert!(
                firmware.moves.is_empty(),
                "the firmware moved before it was warm"
            );
            was_c = firmware.nozzle_c;
        }
        let status = self.get(&format!("/prints/{}/status", self.print_id)).await;
        let tool = &status["printer"]["tools"][0];
        assert_eq!(tool["actual_c"]["value"], json!(NOZZLE_C), "{status}");
        assert_eq!(tool["target_c"]["value"], json!(NOZZLE_C), "{status}");
        steps
    }

    /// Send the printer a line through `OctoPrint`'s own command endpoint, as
    /// a client other than printobserver does.
    pub(crate) fn sent_by_a_client(&self, line: &str) {
        printobserver_octoprint::standin::Terminal::new(self.config.octoprint.clone())
            .send(line)
            .expect("the command endpoint takes the line");
    }

    /// Every pause and every resume `OctoPrint` was sent, by its `action`.
    pub(crate) fn pauses_and_resumes(&self) -> Vec<String> {
        self.octoprint
            .job_requests()
            .iter()
            .filter(|request| request["command"] == "pause")
            .map(|request| request["action"].as_str().unwrap_or("toggle").to_owned())
            .collect()
    }
}

/// Start a server over the configuration, reading this clock, with its event
/// log behind one a journey can have refuse a write.
async fn boot(
    config: &ServerConfig,
    clock: &Arc<SteppedClock>,
    agent: &Arc<StandInAgent>,
) -> (Running, Arc<HeldEvents>) {
    let (stores, held) = HeldEvents::over(Stores::of(Arc::new(
        SqliteStore::open(&config.state_dir).expect("the store opens"),
    )));
    let running = Server::start_with_clock(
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
    .expect("the server starts");
    (running, held)
}

pub(crate) fn merge(body: &mut Value, fields: Value) {
    if let Value::Object(fields) = fields {
        for (key, value) in fields {
            body[key] = value;
        }
    }
}

/// What an action's answer decided: `accepted`, or the refusal's name.
pub(crate) fn decided(answer: &Value) -> String {
    let decision = &answer["record"]["decision"];
    let rejected = &decision["rejected"];
    match (decision.as_str(), rejected) {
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

/// The refusal one answer carries, as its fields.
pub(crate) fn refusal<'answer>(answer: &'answer Value, reason: &str) -> &'answer Value {
    let found = &answer["record"]["decision"]["rejected"][reason];
    assert!(found.is_object(), "{answer} is not refused {reason}");
    found
}

/// The body of a resume a person approved.
pub(crate) fn approved() -> Value {
    json!({ "user_approved": true })
}

/// The body of an adjustment.
fn feedrate() -> Value {
    json!({ "factor": 1.1, "duration_s": 600 })
}

/// Where in layer 138 the extruder stalls.
pub(crate) fn stall_position(bench: &Bench) -> i64 {
    bench.gcode.in_layer(STALL_LAYER, 300)
}

/// Assert one message says what both reminders say, and nothing of a heater
/// other than the nozzle's.
fn assert_only_the_nozzle_heater(message: &str) {
    assert!(
        message.contains("clear the strings off the part"),
        "{message}"
    );
    assert!(!message.contains("heaters"), "{message}");
    assert!(!message.to_lowercase().contains("bed"), "{message}");
}

/// (1) The stall line, then busy lines and a parked position while `OctoPrint`
/// stays `Printing`, give exactly one stop, recorded before the clock has been
/// stepped at all, at the G-code layer the job was in and that layer's own
/// height, saying what to do; the stall and busy lines again add none.
#[tokio::test(flavor = "multi_thread")]
async fn a_stall_is_reported_once_at_its_own_layer_with_what_to_do() {
    let bench = Bench::printing(UNREACHED).await;
    let reached = bench.stalls_at(stall_position(&bench)).await;

    assert_eq!(bench.clock.stepped_s(), 0, "the clock was stepped");
    let payload = &reached["payload"];
    assert_eq!(payload["cause"], json!("extruder_stall"), "{reached}");
    assert_eq!(payload["layer"], json!(STALL_LAYER), "{reached}");
    assert_eq!(payload["z_mm"], json!(z_of(STALL_LAYER)), "{reached}");
    assert_eq!(payload["z_mm"], json!(19.0), "{reached}");
    assert_eq!(payload["nozzle_target_c"], json!(NOZZLE_C), "{reached}");
    assert_eq!(payload["message"], json!(STALL_MESSAGE), "{reached}");

    bench.octoprint.pushes_logs(&[
        STALL,
        BUSY_PROCESSING,
        BUSY_PAUSED_FOR_USER,
        PARKED,
        STALL,
        BUSY_PAUSED_FOR_USER,
    ]);
    bench.polled(5).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);
    assert!(bench.pauses_and_resumes().is_empty(), "a pause was sent");

    let stop = bench.status_stop().await;
    assert_eq!(stop["cause"], json!("extruder_stall"), "{stop}");
    assert_eq!(stop["held_by"], json!("printer_screen"), "{stop}");
    assert_eq!(stop["nozzle_heater_off"], json!(false), "{stop}");
    assert_eq!(stop["since"], reached["received_at"], "{stop}");
    let context = bench
        .get(&format!("/prints/{}/context", bench.print_id))
        .await;
    assert_eq!(context["context"]["printer_stop"], stop, "{context}");
}

/// A stall while the printer's state cannot be read is still one stop at its
/// own layer: only the nozzle target, which that read would have given, is
/// left out.
#[tokio::test(flavor = "multi_thread")]
async fn a_stall_is_reported_while_the_printer_cannot_be_read() {
    let bench = Bench::printing(UNREACHED).await;
    bench.octoprint.fails_printer_reads(true);
    let reached = bench.stalls_at(stall_position(&bench)).await;
    let payload = &reached["payload"];
    assert_eq!(payload["cause"], json!("extruder_stall"), "{reached}");
    assert_eq!(payload["layer"], json!(STALL_LAYER), "{reached}");
    assert!(
        payload.get("nozzle_target_c").is_none_or(Value::is_null),
        "{reached}"
    );
    assert_eq!(payload["message"], json!(STALL_MESSAGE), "{reached}");
}

/// (2) One reminder at 10 minutes and one at 25, and none after; both say to
/// clear the strings, and the second names the nozzle heater and no other. A
/// nozzle target at 0 C during the stop makes the reminder and the end say
/// the heater is off, and the reminder say to clear the heater message and
/// let the nozzle warm before purging; one with no stop open is reported by
/// none of them. Moving on ends the stop once, saying how long it waited.
#[tokio::test(flavor = "multi_thread")]
async fn reminders_come_at_ten_and_twenty_five_minutes_and_the_end_says_how_long() {
    let bench = Bench::printing(UNREACHED).await;
    bench.octoprint.targets(0.0, BED_C);
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [0, 0, 0]);
    bench.octoprint.targets(NOZZLE_C, BED_C);

    let at = stall_position(&bench);
    let reached = bench.stalls_at(at).await;
    bench.at_minute(9).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);

    bench.at_minute(10).await;
    let first = bench.until("printer_stop_waiting", 1).await.remove(0);
    let payload = &first["payload"];
    assert_eq!(payload["stop_event_id"], reached["id"], "{first}");
    assert_eq!(payload["reminder"], json!(1), "{first}");
    assert!(payload["waited_s"].as_i64() >= Some(600), "{first}");
    assert_eq!(payload["nozzle_heater_off"], json!(false), "{first}");
    let message = payload["message"].as_str().unwrap_or_default();
    assert_only_the_nozzle_heater(message);
    assert!(!message.contains("heater"), "{message}");

    bench.heater_times_out().await;
    bench.at_minute(25).await;
    let second = bench.until("printer_stop_waiting", 2).await.remove(1);
    let payload = &second["payload"];
    assert_eq!(payload["reminder"], json!(2), "{second}");
    assert_eq!(payload["nozzle_heater_off"], json!(true), "{second}");
    let message = payload["message"].as_str().unwrap_or_default();
    assert_only_the_nozzle_heater(message);
    assert!(message.contains("The nozzle heater is off."), "{message}");
    assert!(
        message.contains("switches its nozzle heater off"),
        "{message}"
    );
    let warm = message
        .find("Clear the heater message on the printer's screen and let the nozzle warm up")
        .unwrap_or_else(|| panic!("{message} does not say to let the nozzle warm"));
    let purge = message.find("purge").expect("the message says to purge");
    assert!(warm < purge, "{message} purges before the nozzle is warm");

    bench.at_minute(40).await;
    assert_eq!(bench.stop_counts().await, [1, 2, 0]);

    bench.continue_pressed().await;
    bench.warms_up("printer_screen").await;
    bench.firmware_steps().await;
    let ended = bench.until("printer_stop_ended", 1).await.remove(0);
    let payload = &ended["payload"];
    assert_eq!(payload["stop_event_id"], reached["id"], "{ended}");
    assert_eq!(payload["nozzle_heater_off"], json!(true), "{ended}");
    let waited_s = payload["waited_s"].as_i64().expect("the wait is stated");
    assert!(waited_s >= 40 * 60, "{ended}");
    assert_eq!(
        payload["message"],
        json!(format!(
            "The print is moving again after the printer waited {} minutes; its nozzle heater \
             was off during the stop.",
            waited_s / 60
        )),
        "{ended}"
    );

    bench.at_minute(70).await;
    bench.octoprint.targets(0.0, BED_C);
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 2, 1]);
    assert_eq!(bench.status_stop().await, Value::Null);
}

/// (3) The position runs on through the lines `OctoPrint` had already sent as
/// the printer stalled, then stands still: the stop stays open, refuses the
/// agent's and the operator's pauses, and reminds on time; only a later move
/// ends it, once.
#[tokio::test(flavor = "multi_thread")]
async fn lines_sent_ahead_of_the_stall_do_not_end_it() {
    let bench = Bench::printing(UNREACHED).await;
    let at = stall_position(&bench);
    // The sent-ahead lines go through at once: the job is never read twice a
    // poll apart at a position they pass, which would be it standing there.
    bench.clock.holds_still();
    bench.stalls_at(at).await;
    for ahead in [40, 95, 160, 230] {
        bench.at(at + ahead);
        bench.polled(1).await;
    }
    // Time passes again only once the watch has read the last of them.
    bench.polled(3).await;
    bench.clock.runs();
    bench.polled(5).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);

    let agent = bench.as_agent("pause", json!({})).await;
    assert_eq!(decided(&agent), "printer_stop_waiting", "{agent}");
    let operator = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&operator), "printer_stop_waiting", "{operator}");

    bench.at_minute(10).await;
    bench.until("printer_stop_waiting", 1).await;
    bench.at_minute(25).await;
    bench.until("printer_stop_waiting", 2).await;
    assert_eq!(bench.stop_counts().await, [1, 2, 0]);

    bench.at_minute(60).await;
    bench.at(at + 230 + 300);
    let ended = bench.until("printer_stop_ended", 1).await.remove(0);
    assert_eq!(
        ended["payload"]["message"],
        json!("The print is moving again after the printer waited 1 hour."),
        "{ended}"
    );
    bench.at(at + 230 + 600);
    bench.polled(5).await;
    assert_eq!(bench.stop_counts().await, [1, 2, 1]);
    assert!(bench.pauses_and_resumes().is_empty(), "a pause was sent");
}

/// A print that ends while the printer is stopped — cancelled at its own
/// screen, here — closes its stop once, saying the print ended while stopped
/// and how long it waited, in hours and minutes, and no reminder follows the
/// end.
#[tokio::test(flavor = "multi_thread")]
async fn a_print_that_ends_while_stopped_ends_its_stop() {
    let bench = Bench::printing(UNREACHED).await;
    let reached = bench.stalls_at(stall_position(&bench)).await;
    bench.at_minute(10).await;
    bench.until("printer_stop_waiting", 1).await;
    bench.at_minute(25).await;
    bench.until("printer_stop_waiting", 2).await;
    bench.at_minute(72).await;

    bench.octoprint.reports("Operational", JobScript::idle());
    bench.printer_events("print_ended", 1).await;
    let ended = bench.until("printer_stop_ended", 1).await.remove(0);
    let payload = &ended["payload"];
    assert_eq!(payload["stop_event_id"], reached["id"], "{ended}");
    assert_eq!(payload["nozzle_heater_off"], json!(false), "{ended}");
    let waited_s = payload["waited_s"].as_i64().expect("the wait is stated");
    assert!((72 * 60..73 * 60).contains(&waited_s), "{ended}");
    assert_eq!(
        payload["message"],
        json!(
            "The print ended while the printer was stopped, after it had waited 1 hour 12 \
             minutes."
        ),
        "{ended}"
    );

    bench.at_minute(100).await;
    assert_eq!(bench.stop_counts().await, [1, 2, 1]);

    // With no print running, a stall or a pause the firmware asks for is no
    // print's stop.
    bench
        .octoprint
        .pushes_logs(&[STALL, HOST_PAUSE, BUSY_PROCESSING]);
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 2, 1]);
}

/// A stall while `OctoPrint` reports no file position is still one stop,
/// naming no layer; it ends once a position is read again and moves on.
#[tokio::test(flavor = "multi_thread")]
async fn a_stall_with_no_file_position_is_a_stop_at_no_layer() {
    let bench = Bench::printing(UNREACHED).await;
    let at = stall_position(&bench);
    bench.at(at);
    bench.polled(2).await;
    let mut job = JobScript::printing(FILE, bench.gcode.size(), at, PRINT_TIME_S);
    job.filepos = None;
    bench.octoprint.reports("Printing", job);
    bench.polled(2).await;
    bench
        .octoprint
        .pushes_logs(&[STALL, BUSY_PAUSED_FOR_USER, PARKED]);
    let reached = bench.until("printer_stop_reached", 1).await.remove(0);
    let payload = &reached["payload"];
    assert!(payload.get("layer").is_none_or(Value::is_null), "{reached}");
    assert!(payload.get("z_mm").is_none_or(Value::is_null), "{reached}");
    assert_eq!(
        payload["message"],
        json!(
            "The printer stopped itself: its extruder motor stalled. It is parked and waiting at \
             its screen. Purge there until plastic flows cleanly, clear the strings off the part, \
             then press Continue."
        ),
        "{reached}"
    );
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);

    bench.at(at);
    bench.polled(3).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);
    bench.at(at + 300);
    bench.until("printer_stop_ended", 1).await;
}

/// A clock that passes both reminders at once — a host asleep through them —
/// sends one reminder, the second, which says everything the first does.
#[tokio::test(flavor = "multi_thread")]
async fn both_reminders_due_at_once_send_the_second_alone() {
    let bench = Bench::printing(UNREACHED).await;
    bench.stalls_at(stall_position(&bench)).await;
    bench.at_minute(30).await;
    let reminders = bench.until("printer_stop_waiting", 1).await;
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 1, 0]);
    assert_eq!(
        reminders[0]["payload"]["reminder"],
        json!(2),
        "{reminders:?}"
    );
}

/// A reminder or an end the store could not write is written once it can,
/// and a stop whose print ended as its end could not be written is not held
/// over the ended print.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_record_the_store_refused_is_written_once_it_can_be() {
    let bench = Bench::printing(UNREACHED).await;
    let at = stall_position(&bench);
    bench.held.refusing_kind("printer_stop_reached", true);
    bench.at(at);
    bench.polled(2).await;
    bench.octoprint.pushes_logs(&[STALL, BUSY_PAUSED_FOR_USER]);
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [0, 0, 0]);
    assert_eq!(bench.status_stop().await, Value::Null);
    bench.held.refusing_kind("printer_stop_reached", false);
    bench.octoprint.pushes_logs(&[STALL, BUSY_PAUSED_FOR_USER]);
    bench.until("printer_stop_reached", 1).await;
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);

    bench.held.refusing_kind("printer_stop_waiting", true);
    bench.at_minute(10).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);
    bench.held.refusing_kind("printer_stop_waiting", false);
    let reminders = bench.until("printer_stop_waiting", 1).await;
    assert_eq!(
        reminders[0]["payload"]["reminder"],
        json!(1),
        "{reminders:?}"
    );

    bench.held.refusing_kind("printer_stop_ended", true);
    bench.at(at + 300);
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 1, 0]);
    assert_eq!(bench.status_stop().await["cause"], json!("extruder_stall"));
    bench.held.refusing_kind("printer_stop_ended", false);
    bench.until("printer_stop_ended", 1).await;
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 1, 1]);

    let second = bench.stalls_second_time(at + 600).await;
    bench.held.refusing_kind("printer_stop_ended", true);
    bench.octoprint.reports("Operational", JobScript::idle());
    bench.printer_events("print_ended", 1).await;
    bench.polled(4).await;
    bench.held.refusing_kind("printer_stop_ended", false);
    assert_eq!(bench.status_stop().await, Value::Null);
    bench.at_minute(60).await;
    assert_eq!(bench.stop_counts().await, [2, 1, 1], "{second}");
}

/// A stop that begins with the nozzle heater already off says so first, and
/// a server restarted during it still knows the heater was off: the end, once
/// the nozzle is back on and the job moves on, says it was off.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_that_begins_cold_is_remembered_cold_across_a_restart() {
    let mut bench = Bench::printing(UNREACHED).await;
    let at = stall_position(&bench);
    bench.octoprint.targets(0.0, BED_C);
    let reached = bench.stalls_at(at).await;
    let payload = &reached["payload"];
    assert_eq!(payload["nozzle_target_c"], json!(0.0), "{reached}");
    let message = payload["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(
            "The nozzle heater is off. Clear the heater message on the printer's screen and let \
             the nozzle warm up, then purge"
        ),
        "{reached}"
    );

    bench.restart().await;
    assert_eq!(bench.status_stop().await["nozzle_heater_off"], json!(true));
    bench.octoprint.targets(NOZZLE_C, BED_C);
    bench.polled(3).await;
    assert_eq!(bench.status_stop().await["nozzle_heater_off"], json!(false));
    bench.at(at + 300);
    let ended = bench.until("printer_stop_ended", 1).await.remove(0);
    assert_eq!(
        ended["payload"]["nozzle_heater_off"],
        json!(true),
        "{ended}"
    );
    assert!(
        ended["payload"]["message"]
            .as_str()
            .is_some_and(|message| message.ends_with("its nozzle heater was off during the stop.")),
        "{ended}"
    );
}

/// A stall while `OctoPrint` cannot answer for its job is still one stop,
/// naming no layer; once the job reads again, it ends as the job moves on.
#[tokio::test(flavor = "multi_thread")]
async fn a_stall_while_the_job_cannot_be_read_is_a_stop_at_no_layer() {
    let bench = Bench::printing(UNREACHED).await;
    let at = stall_position(&bench);
    bench.at(at);
    bench.polled(2).await;
    bench.octoprint.fails_job_reads(true);
    bench
        .octoprint
        .pushes_logs(&[STALL, BUSY_PAUSED_FOR_USER, PARKED]);
    let reached = bench.until("printer_stop_reached", 1).await.remove(0);
    assert!(
        reached["payload"].get("layer").is_none_or(Value::is_null),
        "{reached}"
    );
    assert_eq!(
        reached["payload"]["cause"],
        json!("extruder_stall"),
        "{reached}"
    );
    bench.octoprint.fails_job_reads(false);
    bench.polled(3).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);
    bench.at(at + 300);
    bench.until("printer_stop_ended", 1).await;
}

/// A job read far past where the printer stopped — beyond what `OctoPrint`
/// sends ahead — is the print moving on at once, with no settled position
/// first; the same jump while `OctoPrint` says `Paused` is not.
#[tokio::test(flavor = "multi_thread")]
async fn a_jump_past_the_lines_sent_ahead_ends_the_stop_unless_paused() {
    let bench = Bench::printing(UNREACHED).await;
    let at = stall_position(&bench);
    bench.stalls_at(at).await;
    let far = at + 8_192;
    assert!(
        far < bench.gcode.size(),
        "the file is too short for the jump"
    );

    bench.reports("Paused", far);
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);
    assert_eq!(bench.status_stop().await["held_by"], json!("octoprint"));

    bench.reports("Printing", far + 8_192);
    let ended = bench.until("printer_stop_ended", 1).await.remove(0);
    assert!(
        ended["payload"]["message"]
            .as_str()
            .is_some_and(|message| message.starts_with("The print is moving again")),
        "{ended}"
    );
}

/// While `OctoPrint` cannot answer for its job, a stop still refuses a pause,
/// and an approved resume is told to continue at the printer: with no job to
/// read, nothing says `OctoPrint` holds the print. Nothing is sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_refuses_while_the_job_cannot_be_read() {
    let bench = Bench::printing(UNREACHED).await;
    let reached = bench.stalls_at(stall_position(&bench)).await;
    bench.octoprint.fails_job_reads(true);
    let paused = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&paused), "printer_stop_waiting", "{paused}");
    let resumed = bench.operator("resume", approved()).await;
    let refused = refusal(&resumed, "continue_at_printer");
    assert_eq!(refused["stop_event_id"], reached["id"], "{resumed}");
    assert!(
        bench.pauses_and_resumes().is_empty(),
        "a pause or resume was sent"
    );
}

/// (4) While a stop waits, an agent's pause, an operator's pause and an
/// adjustment are each refused `printer_stop_waiting`, no scheduled check
/// starts, and `OctoPrint` is sent no pause; a cancel goes through.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_pauses_or_adjusts_a_print_the_printer_stopped() {
    let interval = Duration::from_secs(1);
    let bench = Bench::printing(interval).await;
    bench.until("periodic_observation", 1).await;
    let reached = bench.stalls_at(stall_position(&bench)).await;
    let checks = bench.events("periodic_observation").await.len();

    let agent = bench.as_agent("pause", json!({})).await;
    let refused = refusal(&agent, "printer_stop_waiting");
    assert_eq!(refused["stop_event_id"], reached["id"], "{agent}");
    assert_eq!(refused["cause"], json!("extruder_stall"), "{agent}");
    assert_eq!(refused["since"], reached["received_at"], "{agent}");
    let operator = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&operator), "printer_stop_waiting", "{operator}");
    for (action, fields) in [
        ("set_feedrate_factor", feedrate()),
        (
            "set_flowrate_factor",
            json!({ "factor": 1.05, "duration_s": 600 }),
        ),
        (
            "set_tool_target_c",
            json!({ "tool": 0, "target_c": 205.0, "duration_s": 600 }),
        ),
        (
            "set_bed_target_c",
            json!({ "target_c": 55.0, "duration_s": 600 }),
        ),
    ] {
        let adjusted = bench.operator(action, fields).await;
        assert_eq!(decided(&adjusted), "printer_stop_waiting", "{adjusted}");
    }
    let agent_adjusted = bench
        .as_agent(
            "set_fan_percent",
            json!({ "percent": 40, "duration_s": 600 }),
        )
        .await;
    assert_eq!(
        decided(&agent_adjusted),
        "printer_stop_waiting",
        "{agent_adjusted}"
    );

    tokio::time::sleep(interval * 4).await;
    bench.polled(2).await;
    assert_eq!(
        bench.events("periodic_observation").await.len(),
        checks,
        "a scheduled check ran while the stop waited"
    );
    assert!(bench.pauses_and_resumes().is_empty(), "a pause was sent");
    assert_eq!(bench.octoprint.tool_target_requests(), 0);
    assert!(
        bench.octoprint.commands().is_empty(),
        "an adjustment was sent"
    );

    let cancelled = bench.operator("cancel", json!({})).await;
    assert_eq!(decided(&cancelled), "accepted", "{cancelled}");
    assert_eq!(bench.octoprint.job_commands(), vec!["cancel".to_owned()]);
}

/// (5) A pause asked while `OctoPrint` says `Pausing`, then `Paused`, is
/// refused `pause_already_pending` each time, and `OctoPrint` has been sent
/// exactly one pause.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_pause_is_never_sent() {
    let bench = Bench::printing(UNREACHED).await;
    let first = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&first), "accepted", "{first}");

    bench.state("Pausing");
    bench.polled(2).await;
    let operator = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&operator), "pause_already_pending", "{operator}");
    let agent = bench.as_agent("pause", json!({})).await;
    assert_eq!(decided(&agent), "pause_already_pending", "{agent}");

    bench.state("Paused");
    bench.polled(2).await;
    let operator = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&operator), "pause_already_pending", "{operator}");
    let agent = bench.as_agent("pause", json!({})).await;
    assert_eq!(decided(&agent), "pause_already_pending", "{agent}");

    assert_eq!(bench.pauses_and_resumes(), vec!["pause".to_owned()]);
    assert_eq!(bench.stop_counts().await, [0, 0, 0]);
}

/// (6) A pause the firmware asks for, with none asked here and none planned,
/// is one stop of cause `printer_request`; asked again, it adds none.
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_the_firmware_asks_for_is_a_printer_stop() {
    let bench = Bench::printing(UNREACHED).await;
    let at = bench.gcode.in_layer(UNPLANNED_LAYER, 200);
    bench.at(at);
    bench.polled(2).await;
    bench.octoprint.pushes_logs(&[HOST_PAUSE]);
    let reached = bench.until("printer_stop_reached", 1).await.remove(0);
    let payload = &reached["payload"];
    assert_eq!(payload["cause"], json!("printer_request"), "{reached}");
    assert_eq!(payload["layer"], json!(UNPLANNED_LAYER), "{reached}");
    assert_eq!(
        payload["message"],
        json!(format!(
            "The printer stopped itself: it paused the print at layer {UNPLANNED_LAYER} (Z {:.2} \
             mm). It is waiting at its screen. Do what its screen asks, purge until plastic flows \
             cleanly, clear the strings off the part, then press Continue.",
            z_of(UNPLANNED_LAYER)
        )),
        "{reached}"
    );

    bench.octoprint.targets(0.0, BED_C);
    bench.polled(2).await;
    let resumed = bench.operator("resume", approved()).await;
    let refused = refusal(&resumed, "continue_at_printer");
    let message = refused["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(
            "At the printer: clear the heater message on the printer's screen and let the \
             nozzle warm up, then do what its screen asks, purge"
        ),
        "{resumed}"
    );
    bench.octoprint.targets(NOZZLE_C, BED_C);

    bench.state("Paused");
    bench
        .octoprint
        .pushes_logs(&[HOST_PAUSED, BUSY_PAUSED_FOR_USER, HOST_PAUSE]);
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);
    assert_eq!(bench.status_stop().await["held_by"], json!("octoprint"));
}

/// (7) A server restarted mid-stop still reports the stop, sends only the
/// reminder not yet sent, and records the stop's end.
#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_server_carries_the_stop_on() {
    let mut bench = Bench::printing(UNREACHED).await;
    let at = stall_position(&bench);
    let reached = bench.stalls_at(at).await;
    bench.at_minute(10).await;
    bench.until("printer_stop_waiting", 1).await;

    bench.restart().await;
    let stop = bench.status_stop().await;
    assert_eq!(stop["cause"], json!("extruder_stall"), "{stop}");
    assert_eq!(stop["since"], reached["received_at"], "{stop}");
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 1, 0]);

    bench.at_minute(25).await;
    let reminders = bench.until("printer_stop_waiting", 2).await;
    let numbers: Vec<&Value> = reminders
        .iter()
        .map(|event| &event["payload"]["reminder"])
        .collect();
    assert_eq!(numbers, vec![&json!(1), &json!(2)]);
    bench.at_minute(40).await;
    assert_eq!(bench.stop_counts().await, [1, 2, 0]);

    bench.at(at + 300);
    let ended = bench.until("printer_stop_ended", 1).await.remove(0);
    assert_eq!(ended["payload"]["stop_event_id"], reached["id"], "{ended}");
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 2, 1]);

    // A server restarted after the stop ended reads it as over.
    bench.restart().await;
    assert_eq!(bench.status_stop().await, Value::Null);
    let paused = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");
    bench.at_minute(60).await;
    assert_eq!(bench.stop_counts().await, [1, 2, 1]);
}

/// (7) A planned colour change, and the firmware's pause at it, are the
/// planned change and no printer stop.
#[tokio::test(flavor = "multi_thread")]
async fn a_planned_colour_change_is_no_printer_stop() {
    let bench = Bench::printing(UNREACHED).await;
    bench.at(bench.gcode.change_at - 200);
    bench.polled(2).await;
    bench.reports("Paused", bench.gcode.change_at);
    bench.polled(3).await;
    bench.filament_change().await;
    bench.octoprint.pushes_logs(&[HOST_PAUSE, HOST_PAUSED]);
    let reached = bench.until("filament_change_planned_reached", 1).await;
    assert_eq!(
        reached[0]["payload"]["change"]["layer"],
        json!(PLANNED_CHANGE_LAYER),
        "{reached:?}"
    );
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [0, 0, 0]);
    assert_eq!(bench.status_stop().await, Value::Null);
}

/// (7) An operator's pause, and the firmware saying it paused, are the
/// operator's pause and no printer stop.
#[tokio::test(flavor = "multi_thread")]
async fn an_operators_pause_is_no_printer_stop() {
    let bench = Bench::printing(UNREACHED).await;
    let paused = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");
    bench.octoprint.pushes_logs(&[HOST_PAUSE, HOST_PAUSED]);
    bench.state("Paused");
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [0, 0, 0]);
    assert_eq!(bench.until("action_executed", 1).await.len(), 1);
    assert_eq!(bench.pauses_and_resumes(), vec!["pause".to_owned()]);

    // Resumed from elsewhere — at the printer, or in OctoPrint's own page —
    // the operator's pause is over, so the firmware's next pause is its own.
    bench.state("Printing");
    bench.polled(3).await;
    bench.octoprint.pushes_logs(&[HOST_PAUSE]);
    let reached = bench.until("printer_stop_reached", 1).await.remove(0);
    assert_eq!(
        reached["payload"]["cause"],
        json!("printer_request"),
        "{reached}"
    );
}

/// (7) A filament change the file does not plan is the ledger's unplanned
/// signal and a printer stop of cause `filament_request`.
#[tokio::test(flavor = "multi_thread")]
async fn an_unplanned_filament_change_is_a_filament_request() {
    let bench = Bench::printing(UNREACHED).await;
    bench.at(bench.gcode.in_layer(UNPLANNED_LAYER, 200));
    bench.polled(2).await;
    bench.filament_change().await;
    let signalled = bench.until("filament_change_signalled", 1).await;
    assert_eq!(signalled.len(), 1, "{signalled:?}");
    let reached = bench.until("printer_stop_reached", 1).await.remove(0);
    let payload = &reached["payload"];
    assert_eq!(payload["cause"], json!("filament_request"), "{reached}");
    assert_eq!(payload["layer"], json!(UNPLANNED_LAYER), "{reached}");
    assert!(
        payload["message"]
            .as_str()
            .is_some_and(|message| message.contains("it asked for a filament change")),
        "{reached}"
    );
    bench.filament_change().await;
    bench.polled(3).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);

    bench.octoprint.targets(0.0, BED_C);
    bench.at_minute(10).await;
    let reminder = bench.until("printer_stop_waiting", 1).await.remove(0);
    let message = reminder["payload"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(
            "Clear the heater message on the printer's screen and let the nozzle warm up, then \
             load the filament it asks for and purge"
        ),
        "{reminder}"
    );
}

/// (8) The whole recovery at the printer's screen, against the stand-in
/// firmware: with the heater timed out, an approved operator's resume is
/// refused `continue_at_printer`, giving the steps in order, and nothing
/// reaches the firmware. Continue puts its own target back, with no heat sent
/// from here; the stop stays open while it warms without moving; it makes no
/// move below its target; and the stop ends once, as the job moves on.
#[tokio::test(flavor = "multi_thread")]
async fn a_stall_is_recovered_at_the_printers_screen() {
    let bench = Bench::printing(UNREACHED).await;
    let at = stall_position(&bench);
    let reached = bench.stalls_at(at).await;
    bench.heater_times_out().await;
    assert_eq!(bench.status_stop().await["nozzle_heater_off"], json!(true));

    let resumed = bench.operator("resume", approved()).await;
    let refused = refusal(&resumed, "continue_at_printer");
    assert_eq!(refused["stop_event_id"], reached["id"], "{resumed}");
    let message = refused["message"].as_str().unwrap_or_default();
    let order: Vec<usize> = [
        "clear the heater message on the printer's screen and let the nozzle warm up",
        "purge there until plastic flows cleanly",
        "clear the strings off the part",
        "press Continue",
    ]
    .iter()
    .map(|step| {
        message
            .find(step)
            .unwrap_or_else(|| panic!("{message} does not say to {step}"))
    })
    .collect();
    assert!(order.is_sorted(), "{message} gives the steps out of order");

    // The firmware looks at what it was sent: nothing reached it.
    bench.firmware_takes().await;
    {
        let firmware = bench.firmware();
        assert_eq!(firmware.phase, Phase::StallScreen);
        assert_eq!(
            firmware.queued,
            Vec::<Sent>::new(),
            "something queued behind the screen"
        );
        assert_eq!(json!(firmware.target_c), json!(0.0));
        assert_eq!(firmware.position, at);
    }
    assert!(bench.pauses_and_resumes().is_empty(), "a resume was sent");
    assert_eq!(bench.octoprint.tool_target_requests(), 0, "heat was sent");
    assert!(bench.octoprint.commands().is_empty(), "a command was sent");

    // Continue is pressed: the firmware puts its own target back and warms
    // up without moving.
    bench.continue_pressed().await;
    assert_eq!(json!(bench.firmware().target_c), json!(NOZZLE_C));
    let steps = bench.warms_up("printer_screen").await;
    assert!(steps >= 4, "the nozzle warmed in {steps} steps");
    assert_eq!(bench.firmware().phase, Phase::Printing);
    assert_eq!(
        bench.position(),
        at,
        "the job moved while the nozzle warmed"
    );

    bench.firmware_steps().await;
    assert_eq!(bench.position(), at + MOVE_BYTES);
    let ended = bench.until("printer_stop_ended", 1).await.remove(0);
    assert_eq!(ended["payload"]["stop_event_id"], reached["id"], "{ended}");
    assert_eq!(
        ended["payload"]["nozzle_heater_off"],
        json!(true),
        "{ended}"
    );
    bench.firmware_steps().await;
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 1]);
    assert_eq!(bench.status_stop().await, Value::Null);
    let status = bench
        .get(&format!("/prints/{}/status", bench.print_id))
        .await;
    assert_eq!(status["job"]["state"], json!("printing"), "{status}");
    {
        let firmware = bench.firmware();
        assert_eq!(firmware.moves.len(), 2, "{:?}", firmware.moves);
        assert_eq!(firmware.moves_below_target(), Vec::new());
        assert_eq!(
            firmware.ran,
            Vec::<Sent>::new(),
            "the firmware ran something sent"
        );
    }
    assert_eq!(bench.octoprint.tool_target_requests(), 0, "heat was sent");
    assert!(bench.pauses_and_resumes().is_empty(), "a resume was sent");
}

/// (9) A pause queued as the printer stalled waits behind the stand-in
/// firmware's stall screen; once Continue is pressed and the nozzle is warm,
/// the firmware runs it and holds the print with the job unmoved: the stop
/// stays open and `OctoPrint` holds it. The heater times out again. An
/// adjustment, a pause, the agent's resume and an operator's resume without
/// approval are refused and reach the firmware as nothing; the approved one
/// sends exactly one resume and no heat, the firmware puts its own target
/// back and reheats before its first move, and the stop ends once, after the
/// job moves on.
///
/// `OctoPrint`'s pause script sends the firmware's own pause, which the
/// firmware answers as it runs it, and its resume script the firmware's own
/// resume: that is what lets a resume of a cold nozzle through printobserver
/// go out, the printer warming it itself (`resume_restoring.rs` drives the
/// rest).
#[tokio::test(flavor = "multi_thread")]
async fn a_pause_queued_as_it_stalled_is_resumed_once_a_person_approves() {
    let bench = Bench::printing(UNREACHED).await;
    bench.octoprint.pause_scripts(&["M601"], &["M602"]);
    let at = stall_position(&bench);
    bench.at(at);
    let paused = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");
    bench.firmware_takes().await;
    assert_eq!(bench.firmware().octoprint_state(), "Pausing");

    let reached = bench.stalls_at(at).await;
    assert_eq!(bench.firmware().queued, vec![Sent::Pause]);
    assert_eq!(
        bench.status_stop().await["held_by"],
        json!("printer_screen")
    );
    bench.heater_times_out().await;

    // Continue is pressed: the firmware warms up, then runs the queued pause.
    bench.continue_pressed().await;
    bench.warms_up("printer_screen").await;
    {
        let firmware = bench.firmware();
        assert_eq!(firmware.phase, Phase::Paused);
        assert_eq!(firmware.ran, vec![Sent::Pause]);
        assert_eq!(firmware.position, at, "the job moved");
        assert!(firmware.moves.is_empty(), "the firmware moved");
    }
    // The firmware says it paused: the pause its host sent it.
    bench.octoprint.pushes_logs(&[HOST_PAUSE]);
    bench.polled(3).await;
    let status = bench
        .get(&format!("/prints/{}/status", bench.print_id))
        .await;
    assert_eq!(status["job"]["state"], json!("paused"), "{status}");
    let stop = bench.status_stop().await;
    assert_eq!(stop["held_by"], json!("octoprint"), "{stop}");
    bench.heater_times_out().await;
    assert_eq!(bench.status_stop().await["nozzle_heater_off"], json!(true));
    assert_eq!(bench.stop_counts().await, [1, 0, 0]);

    let adjusted = bench.operator("set_feedrate_factor", feedrate()).await;
    assert_eq!(decided(&adjusted), "printer_stop_waiting", "{adjusted}");
    let again = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&again), "printer_stop_waiting", "{again}");
    let agent = bench.as_agent("resume", approved()).await;
    assert_ne!(decided(&agent), "accepted", "{agent}");
    let unapproved = bench.operator("resume", json!({})).await;
    assert_eq!(decided(&unapproved), "resume_not_approved", "{unapproved}");
    bench.firmware_takes().await;
    {
        let firmware = bench.firmware();
        assert_eq!(firmware.phase, Phase::Paused);
        assert_eq!(
            firmware.ran,
            vec![Sent::Pause],
            "a refused action reached it"
        );
        assert_eq!(json!(firmware.target_c), json!(0.0));
    }
    assert_eq!(bench.pauses_and_resumes(), vec!["pause".to_owned()]);
    assert!(
        bench.octoprint.printhead_requests().is_empty(),
        "an adjustment was sent"
    );

    let resumed = bench.operator("resume", approved()).await;
    assert_eq!(decided(&resumed), "accepted", "{resumed}");
    assert_eq!(
        bench.pauses_and_resumes(),
        vec!["pause".to_owned(), "resume".to_owned()]
    );

    // The firmware takes the resume: it puts its own target back, reheats
    // without moving, then prints on.
    bench.firmware_takes().await;
    {
        let firmware = bench.firmware();
        assert_eq!(firmware.ran, vec![Sent::Pause, Sent::Resume]);
        assert_eq!(json!(firmware.target_c), json!(NOZZLE_C));
    }
    assert_eq!(bench.octoprint.tool_target_requests(), 0, "heat was sent");
    bench.warms_up("printer_screen").await;
    assert_eq!(
        bench.position(),
        at,
        "the job moved while the nozzle warmed"
    );
    bench.firmware_steps().await;
    let ended = bench.until("printer_stop_ended", 1).await.remove(0);
    assert_eq!(ended["payload"]["stop_event_id"], reached["id"], "{ended}");
    bench.firmware_steps().await;
    bench.polled(4).await;
    assert_eq!(bench.stop_counts().await, [1, 0, 1]);
    assert_eq!(bench.status_stop().await, Value::Null);
    {
        let firmware = bench.firmware();
        assert_eq!(firmware.moves.len(), 2, "{:?}", firmware.moves);
        assert_eq!(firmware.moves_below_target(), Vec::new());
        assert_eq!(firmware.ran, vec![Sent::Pause, Sent::Resume]);
    }
    assert_eq!(bench.octoprint.tool_target_requests(), 0, "heat was sent");
    assert_eq!(
        bench.pauses_and_resumes(),
        vec!["pause".to_owned(), "resume".to_owned()]
    );
}

/// (10) With `OctoPrint` saying `Pausing`, then `Resuming`, and the printer
/// not moving, an approved operator's resume sends nothing and is answered
/// `pause_state_changing` saying what to wait for.
#[tokio::test(flavor = "multi_thread")]
async fn a_resume_while_octoprint_is_pausing_or_resuming_sends_nothing() {
    let bench = Bench::printing(UNREACHED).await;
    let paused = bench.operator("pause", json!({})).await;
    assert_eq!(decided(&paused), "accepted", "{paused}");

    for (state, word) in [("Pausing", "pausing"), ("Resuming", "resuming")] {
        bench.state(state);
        bench.polled(2).await;
        let resumed = bench.operator("resume", approved()).await;
        let refused = refusal(&resumed, "pause_state_changing");
        assert_eq!(refused["state"], json!(word), "{resumed}");
        assert!(
            refused["message"]
                .as_str()
                .is_some_and(|message| message.contains("nothing was sent")),
            "{resumed}"
        );
    }
    assert_eq!(bench.pauses_and_resumes(), vec!["pause".to_owned()]);
}

/// (10) While the printer's screen holds a stop, the same resume asked as
/// `OctoPrint` says `Pausing`, then `Resuming`, is answered
/// `continue_at_printer`, and sends nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_resume_while_the_screen_holds_a_stop_says_to_continue_there() {
    let bench = Bench::printing(UNREACHED).await;
    let reached = bench.stalls_at(stall_position(&bench)).await;
    for state in ["Pausing", "Resuming"] {
        bench.state(state);
        bench.polled(2).await;
        let resumed = bench.operator("resume", approved()).await;
        let refused = refusal(&resumed, "continue_at_printer");
        assert_eq!(refused["stop_event_id"], reached["id"], "{resumed}");
    }
    assert!(bench.pauses_and_resumes().is_empty(), "a resume was sent");
    assert_eq!(bench.octoprint.tool_target_requests(), 0, "heat was sent");
}
