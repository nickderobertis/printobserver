//! A print the agent corrects and whose speed the nozzle follows, through the
//! real server and the real `OctoPrint` adapter.
//!
//! The printer is the scripted `OctoPrint` the adapter's `standin` feature
//! compiles: a real HTTP server and a real push socket on a loopback socket.
//! It holds one generated file, **synthetic**, in `PrusaSlicer` 2.9.6's G-code
//! syntax rather than sliced by it: a hollow square sliced for PETG at 250 C,
//! whose own lines set the nozzle to 235 C before layer [`FIRST_CHANGE_LAYER`]
//! and to 245 C before layer [`SECOND_CHANGE_LAYER`] — or, for the journeys
//! about a material with no entry, the same file sliced for PLA at 215 C. The
//! print is started through printobserver's own start, over a spool of that
//! material registered and loaded through the real spool routes, so the start's
//! material check is the one that names the print's material.
//!
//! Everything on this side of that socket is the real program: the adapter, the
//! watch, the policy, the speed rule, the store and the API. Time is a clock the
//! journey steps, so a two-minute wait takes no two minutes. What is asserted
//! is what a client observes: the answer to each action, the history, and what
//! the scripted printer received and holds.

use core::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use printobserver_core::store::Stores;
use printobserver_core::{Clock, SystemClock};
use printobserver_obico::{ObicoVision, ObicoVisionConfig};
use printobserver_octoprint::OctoPrintPrinter;
use printobserver_octoprint::standin::{HeatOrSpeed, JobScript, ScriptedOctoPrint, Terminal};
use printobserver_server::{Ports, Running, Server, ServerConfig};
use printobserver_store_sqlite::SqliteStore;
use printobserver_types::Timestamp;
use printobserver_types::serde_json::{Value, json};
use tempfile::TempDir;

use crate::agent::StandInAgent;
use crate::world::{OPERATOR, SECRET, document, failure_alert, presenting, set, write};

/// The file every journey prints.
pub const FILE: &str = "funnel-petg.gcode";

/// The nozzle target the file is sliced at, in degrees Celsius.
pub const FILE_C: f64 = 250.0;

/// The nozzle target the file's own line sets before
/// [`FIRST_CHANGE_LAYER`], in degrees Celsius.
pub const FIRST_CHANGE_C: f64 = 235.0;

/// The nozzle target the file's own line sets before
/// [`SECOND_CHANGE_LAYER`], in degrees Celsius.
pub const SECOND_CHANGE_C: f64 = 245.0;

/// The layer the file first changes the nozzle's target before.
pub const FIRST_CHANGE_LAYER: u32 = 20;

/// The layer the file changes the nozzle's target before a second time.
pub const SECOND_CHANGE_LAYER: u32 = 40;

/// The nozzle target the PLA file is sliced at, in degrees Celsius.
pub const PLA_C: f64 = 215.0;

/// How many layers the file has.
const LAYERS: u32 = 60;

/// The bed's target, in degrees Celsius.
const BED_C: f64 = 85.0;

/// What the file's analysis says tool 0 feeds over the whole of it, in
/// millimetres: a few grams, which a full roll holds.
const ANALYSED_MM: f64 = 1_000.0;

/// How often the watch reads the machine.
const POLL: Duration = Duration::from_millis(200);

/// How long a journey waits for what the server should record.
const PATIENCE: Duration = Duration::from_secs(20);

/// A scheduled-check interval no journey reaches.
const UNREACHED: Duration = Duration::from_secs(24 * 60 * 60);

/// How long the job has been printing when a journey begins, in seconds.
const PRINT_TIME_S: i64 = 3_600;

/// The `Obico` print the alert opening the agent's turn is about.
const OBICO_PRINT: i64 = 4211;

/// A clock the journey steps: the host's own time, plus what has been stepped.
#[derive(Debug, Default)]
pub struct SteppedClock {
    /// What has been stepped, in seconds.
    stepped_s: AtomicI64,
}

impl SteppedClock {
    /// Step the clock on by `seconds`.
    pub fn step(&self, seconds: i64) {
        self.stepped_s.fetch_add(seconds, Ordering::SeqCst);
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

/// The generated file, with where each of its layers begins.
pub struct Gcode {
    /// The file's text.
    pub text: String,
    /// The offset of each layer's `;LAYER_CHANGE` line, layer 1 first.
    layer_at: Vec<i64>,
}

impl Gcode {
    /// An offset just inside one layer: past its `;LAYER_CHANGE` line, and
    /// past a target the file sets before it.
    #[must_use]
    pub fn in_layer(&self, layer: u32) -> i64 {
        let index = usize::try_from(layer - 1).expect("a small layer");
        self.layer_at
            .get(index + 1)
            .map_or_else(|| self.size() - 1, |next| next - 1)
    }

    /// The offset of one layer's own first line: short of a target the file
    /// sets inside it.
    #[must_use]
    pub fn start_of(&self, layer: u32) -> i64 {
        self.layer_at[usize::try_from(layer - 1).expect("a small layer")]
    }

    /// The file's size in bytes.
    #[must_use]
    pub fn size(&self) -> i64 {
        i64::try_from(self.text.len()).expect("a small file")
    }
}

/// Synthetic: a hollow 20 mm square in `PrusaSlicer` 2.9.6's G-code syntax,
/// [`LAYERS`] layers high, sliced for `material` at `nozzle_c`, and — for PETG
/// — setting the nozzle to `first_change_c` and [`SECOND_CHANGE_C`] at the
/// start of its two change layers, as a slice with per-height temperatures
/// writes them.
#[must_use]
pub fn gcode(material: &str, nozzle_c: f64, first_change_c: f64) -> Gcode {
    gcode_with(material, nozzle_c, first_change_c, &[], &[])
}

/// Synthetic: [`gcode`]'s file with `start` written at the end of its start
/// G-code, and each of `layers` written at the start of its layer, after the
/// target the file itself sets there — as a slice whose start G-code and
/// per-height settings set them writes them.
#[must_use]
pub fn gcode_with(
    material: &str,
    nozzle_c: f64,
    first_change_c: f64,
    start: &[&str],
    layers: &[(u32, &str)],
) -> Gcode {
    let mut text = format!(
        "; Synthetic: generated by a test in PrusaSlicer 2.9.6's G-code syntax, not sliced \
         by it.\n\
         ; generated by PrusaSlicer 2.9.6+linux-x64-GTK3 on 2026-12-01 at 09:00:00 UTC\n\n\
         M107\n;TYPE:Custom\nM83 ; use relative distances for extrusion\nG90\nG28\n\
         M140 S{BED_C:.0}\nM104 S{nozzle_c:.0}\nM190 S{BED_C:.0}\nM109 S{nozzle_c:.0}\n\
         G1 Z0.2 F720\n"
    );
    for line in start {
        let _ = writeln!(text, "{line}");
    }
    let mut layer_at = Vec::new();
    for layer in 1..=LAYERS {
        layer_at.push(i64::try_from(text.len()).expect("a small file"));
        let z = f64::from(layer) * 0.2;
        let _ = write!(
            text,
            ";LAYER_CHANGE\n;Z:{z:.2}\n;HEIGHT:0.2\n;BEFORE_LAYER_CHANGE\nG92 E0.0\n;{z:.2}\n\n\
             G1 Z{z:.2} F720\n;AFTER_LAYER_CHANGE\n;{z:.2}\n"
        );
        if material == "PETG" && layer == FIRST_CHANGE_LAYER {
            let _ = writeln!(text, "M104 S{first_change_c:.0}");
        }
        if material == "PETG" && layer == SECOND_CHANGE_LAYER {
            let _ = writeln!(text, "M104 S{SECOND_CHANGE_C:.0}");
        }
        for (_, line) in layers.iter().filter(|(at, _)| *at == layer) {
            let _ = writeln!(text, "{line}");
        }
        text.push_str("G1 X100 Y100 F12000\n;TYPE:External perimeter\n;WIDTH:0.45\n");
        for pass in 0..4 {
            let inset = f64::from(pass) * 0.4;
            let (low, high) = (100.0 + inset, 120.0 - inset);
            let _ = write!(
                text,
                "G1 X{high:.3} Y{low:.3} E.65\nG1 X{high:.3} Y{high:.3} E.65\n\
                 G1 X{low:.3} Y{high:.3} E.65\nG1 X{low:.3} Y{low:.3} E.65\n"
            );
        }
    }
    let _ = write!(
        text,
        ";TYPE:Custom\nG1 E-2 F2100 ; retract\nG1 Z30 F720\nM107\nM84 ; disable motors\n\n\
         ; prusaslicer_config = begin\n; filament_colour = #ffffff\n\
         ; filament_type = {material}\n; prusaslicer_config = end\n"
    );
    Gcode { text, layer_at }
}

/// What a journey's print is.
pub struct Setup {
    /// The material the file is sliced for and the spool is.
    pub material: &'static str,
    /// The sheet the start declares.
    pub sheet: &'static str,
    /// The nozzle target the file is sliced at.
    pub nozzle_c: f64,
    /// The nozzle target the file's first change sets.
    pub first_change_c: f64,
    /// A change to the configuration, beyond granting the agent the nozzle.
    pub edit: fn(&mut toml::Value),
    /// Lines the file's start G-code ends with.
    pub start: &'static [&'static str],
    /// Lines the file writes at the start of a layer, by layer.
    pub layers: &'static [(u32, &'static str)],
}

impl Setup {
    /// A PETG print sliced at 250 C, under the journeys' own configuration.
    #[must_use]
    pub fn petg() -> Self {
        Self {
            material: "PETG",
            sheet: "textured-pei",
            nozzle_c: FILE_C,
            first_change_c: FIRST_CHANGE_C,
            edit: |_| {},
            start: &[],
            layers: &[],
        }
    }

    /// A PLA print sliced at 215 C, a material the speed rule has no entry for.
    #[must_use]
    pub fn pla() -> Self {
        Self {
            material: "PLA",
            sheet: "smooth-pei",
            nozzle_c: PLA_C,
            first_change_c: FIRST_CHANGE_C,
            edit: |_| {},
            start: &[],
            layers: &[],
        }
    }
}

/// A real server watching the scripted printer print the generated file.
pub struct Bench {
    /// The journey's root, holding the server's state.
    _root: TempDir,
    /// The configuration the server runs under.
    config: ServerConfig,
    /// The scripted printer.
    pub octoprint: ScriptedOctoPrint,
    /// The clock the server reads.
    pub clock: Arc<SteppedClock>,
    /// The supervising agent.
    agent: Arc<StandInAgent>,
    /// The server, while it runs.
    server: Option<Running>,
    /// The client, presenting the operator's credential.
    client: reqwest::Client,
    /// The print, once it has started.
    pub print_id: String,
    /// The detector's own identifier of that print.
    obico_print: i64,
    /// The file it prints.
    pub gcode: Gcode,
    /// The agent's turn, once one has been opened: its client and session.
    turn: tokio::sync::Mutex<Option<(reqwest::Client, String)>>,
    /// The one write the store fails, once, without carrying it out.
    refused: Option<&'static str>,
}

impl Bench {
    /// A server watching the scripted printer print the file, started through
    /// printobserver, early in it, with its index built.
    pub async fn printing(setup: Setup) -> Self {
        let mut configured = |document: &mut toml::Value| {
            grant_the_agent_the_nozzle(document);
            (setup.edit)(document);
        };
        let gcode = gcode_with(
            setup.material,
            setup.nozzle_c,
            setup.first_change_c,
            setup.start,
            setup.layers,
        );
        Self::over(
            setup.material,
            setup.sheet,
            gcode,
            setup.nozzle_c,
            &mut configured,
        )
        .await
    }

    /// A server over the configuration `edit` writes, started as
    /// [`Bench::printing`] starts one.
    pub async fn over(
        material: &str,
        sheet: &str,
        gcode: Gcode,
        nozzle_c: f64,
        edit: &mut dyn FnMut(&mut toml::Value),
    ) -> Self {
        let octoprint = ScriptedOctoPrint::start();
        octoprint.holds_file(FILE, gcode.text.clone().into_bytes(), ANALYSED_MM);
        octoprint.targets(nozzle_c, BED_C);
        octoprint.tools_read(nozzle_c);
        octoprint.reports("Operational", JobScript::idle());
        let root = TempDir::new().expect("a journey's own root");
        let mut configured = document(root.path(), &octoprint.base_url());
        set(
            &mut configured,
            "octoprint.api_key",
            toml::Value::String(octoprint.api_key()),
        );
        edit(&mut configured);
        let path = write(root.path(), &configured);
        let mut config = ServerConfig::load(&path).expect("the configuration is accepted");
        config.printer_poll = POLL;
        config.observation_interval = UNREACHED;
        Self::boot(root, config, octoprint, gcode, material, sheet).await
    }

    /// A server over a configuration already loaded, started as
    /// [`Bench::printing`] starts one, the scripted printer holding the file.
    pub async fn boot(
        root: TempDir,
        mut config: ServerConfig,
        octoprint: ScriptedOctoPrint,
        gcode: Gcode,
        material: &str,
        sheet: &str,
    ) -> Self {
        config.printer_poll = POLL;
        config.observation_interval = UNREACHED;
        let clock = Arc::new(SteppedClock::default());
        let agent = StandInAgent::new();
        let server = started_over(&config, &clock, &agent, None).await;
        let mut bench = Self {
            _root: root,
            config,
            octoprint,
            clock,
            agent,
            server: Some(server),
            client: presenting(OPERATOR),
            print_id: String::new(),
            obico_print: OBICO_PRINT,
            gcode,
            turn: tokio::sync::Mutex::new(None),
            refused: None,
        };
        bench.connected().await;
        bench.polled(2).await;
        bench.loaded_with(material).await;
        bench.started(material, sheet).await;
        bench
    }

    /// The server, while it runs.
    fn server(&self) -> &Running {
        self.server.as_ref().expect("the server is running")
    }

    /// [`Bench::restart`], over a store that fails its next `write` once
    /// without carrying it out.
    pub async fn restart_refusing_once(&mut self, write: &'static str) {
        self.refused = Some(write);
        self.restart().await;
    }

    /// Stop the server and start another over the same state, the same
    /// printer and the same clock, as a host that restarts printobserver does.
    pub async fn restart(&mut self) {
        if let Some(server) = self.server.take() {
            server.stop().await;
        }
        self.server =
            Some(started_over(&self.config, &self.clock, &self.agent, self.refused.take()).await);
        *self.turn.lock().await = None;
        self.connected().await;
        self.polled(2).await;
    }

    /// Have the job stand at one file position in one of `OctoPrint`'s own
    /// states, and wait until the watch has read it.
    pub async fn reports(&self, state: &str, position: i64) {
        let mut job = JobScript::printing(FILE, self.gcode.size(), position, PRINT_TIME_S);
        state.clone_into(&mut job.state);
        self.octoprint.reports(state, job);
        self.polled(3).await;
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
    pub async fn polled(&self, reads: usize) {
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

    /// Register a full roll of one material and load it onto tool 0.
    async fn loaded_with(&self, material: &str) {
        let registered = self
            .post_to(
                "/spools/actions/register_spool",
                &json!({
                    "name": format!("{material} roll"),
                    "material": material,
                    "initial_g": 1000.0,
                    "reason": "a full roll goes on the printer",
                    "actor": "operator",
                }),
            )
            .await;
        let spool = registered["spool"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("the spool registers: {registered}"))
            .to_owned();
        let loaded = self
            .post_to(
                &format!("/spools/{spool}/actions/load_spool"),
                &json!({ "tool": 0, "reason": "onto the only tool", "actor": "operator" }),
            )
            .await;
        assert!(loaded.get("error").is_none(), "{loaded}");
    }

    /// Start the file through printobserver, as the operator, then have the
    /// printer print it early on, and wait until the print's index is built.
    async fn started(&mut self, material: &str, sheet: &str) {
        let asked = printobserver_types::PrintId::new().to_string();
        let started = self
            .post_to(
                &format!("/prints/{asked}/actions/start_print"),
                &json!({
                    "file_name": FILE,
                    "manifest": {
                        "file_name": FILE,
                        "material": material,
                        "nozzle_diameter_mm": 0.4,
                        "slicer_profile": "0.20mm STRUCTURAL",
                        "sheet": sheet,
                        "allowed": {},
                        "metadata": {},
                    },
                    "reason": "the next print in the queue",
                    "actor": "operator",
                }),
            )
            .await;
        assert_eq!(
            started["record"]["outcome"],
            json!("succeeded"),
            "{started}"
        );
        started["record"]["print_id"]
            .as_str()
            .expect("the start names its print")
            .clone_into(&mut self.print_id);
        self.at(self.gcode.in_layer(10)).await;
        self.until_context("the print's index to be built", |context| {
            context["slicer"].is_object()
        })
        .await;
    }

    /// End the print at the printer and start the same file again through
    /// printobserver, as [`Bench::printing`] starts it; the bench's print is
    /// the new one from then on. The agent's turn ends first: a print a turn
    /// holds does not close.
    pub async fn starts_the_next_print(&mut self, material: &str, sheet: &str) {
        self.agent.release_turns();
        *self.turn.lock().await = None;
        self.obico_print += 1;
        self.octoprint.reports("Operational", JobScript::idle());
        self.until("print_ended", 1).await;
        self.started(material, sheet).await;
    }

    /// Have the job stand at one file position, and wait until the watch has
    /// read it.
    pub async fn at(&self, position: i64) {
        self.octoprint.reports(
            "Printing",
            JobScript::printing(FILE, self.gcode.size(), position, PRINT_TIME_S),
        );
        self.polled(3).await;
    }

    /// One JSON read of the versioned surface.
    pub async fn get(&self, path: &str) -> Value {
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

    /// The status one read of the versioned surface is answered with.
    pub async fn status_of(&self, path: &str) -> reqwest::StatusCode {
        self.client
            .get(format!("{}{path}", self.server().base_url()))
            .send()
            .await
            .expect("the server answers")
            .status()
    }

    /// One JSON post of the versioned surface, as the operator.
    async fn post_to(&self, path: &str, body: &Value) -> Value {
        self.client
            .post(format!("{}{path}", self.server().base_url()))
            .json(body)
            .send()
            .await
            .expect("the server answers")
            .json()
            .await
            .expect("a JSON answer")
    }

    /// The print's context, as the operator reads it.
    pub async fn context(&self) -> Value {
        self.get(&format!("/prints/{}/context", self.print_id))
            .await
            .get("context")
            .cloned()
            .expect("the context read carries the context")
    }

    /// Wait until the context reads as `wanted` says.
    pub async fn until_context(&self, waiting: &str, wanted: impl Fn(&Value) -> bool) {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let context = self.context().await;
            if wanted(&context) {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "waited for {waiting}: {context}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Ask for one action as the operator, with these fields beside the reason.
    pub async fn operator(&self, action: &str, fields: Value) -> Value {
        let mut body = json!({ "reason": "the operator asked for it", "actor": "operator" });
        merge(&mut body, fields);
        self.post_to(
            &format!("/prints/{}/actions/{action}", self.print_id),
            &body,
        )
        .await
    }

    /// Ask for one action as the agent, from inside the one turn an alert
    /// opened for it, which stays open until the bench is dropped.
    pub async fn agent(&self, action: &str, fields: Value) -> Value {
        let (client, session) = self.turn().await;
        let mut body = json!({
            "reason": "the agent asked for it",
            "actor": { "agent": { "session_name": session } },
        });
        merge(&mut body, fields);
        client
            .post(format!(
                "{}/prints/{}/actions/{action}",
                self.server().base_url(),
                self.print_id
            ))
            .json(&body)
            .send()
            .await
            .expect("the server answers")
            .json()
            .await
            .expect("a JSON answer")
    }

    /// Keep one setting of the print as the operator, or release it, answering
    /// the answer.
    pub async fn hold(&self, setting: &str, held: bool) -> Value {
        self.post_to(
            &format!("/prints/{}/hold_setting", self.print_id),
            &json!({
                "reason": "the operator wants it left",
                "actor": "operator",
                "setting": setting,
                "held": held,
            }),
        )
        .await
    }

    /// Ask to keep one setting, or to release it, as the agent, from inside its
    /// turn, answering the status and the answer.
    pub async fn agent_holds(&self, setting: &str, held: bool) -> (reqwest::StatusCode, Value) {
        let (client, session) = self.turn().await;
        let response = client
            .post(format!(
                "{}/prints/{}/hold_setting",
                self.server().base_url(),
                self.print_id
            ))
            .json(&json!({
                "reason": "the agent wants it left",
                "actor": { "agent": { "session_name": session } },
                "setting": setting,
                "held": held,
            }))
            .send()
            .await
            .expect("the server answers");
        let status = response.status();
        (status, response.json().await.expect("a JSON answer"))
    }

    /// The bounds the agent reads in its own context, from inside its turn.
    pub async fn agents_bounds(&self) -> Value {
        let (client, _) = self.turn().await;
        let read: Value = client
            .get(format!(
                "{}/prints/{}/context",
                self.server().base_url(),
                self.print_id
            ))
            .send()
            .await
            .expect("the server answers")
            .json()
            .await
            .expect("a JSON answer");
        read["context"]["bounds"]["allowed"].clone()
    }

    /// The agent's turn: opened once, by a failure alert about this print, and
    /// held open.
    async fn turn(&self) -> (reqwest::Client, String) {
        self.turn_over(false).await
    }

    /// Have the detector alert about this print, saying it paused it, which
    /// opens the agent's turn.
    pub async fn detector_paused(&self) {
        self.turn_over(true).await;
    }

    /// [`Bench::turn`], opened by an alert saying whether the detector paused
    /// the print.
    async fn turn_over(&self, paused: bool) -> (reqwest::Client, String) {
        let mut turn = self.turn.lock().await;
        if let Some((client, session)) = turn.as_ref() {
            return (client.clone(), session.clone());
        }
        self.agent.hold_turns();
        let issued = self.agent.passes().len();
        let mut alert = failure_alert(self.obico_print, "http://127.0.0.1:1/frame.jpg");
        alert["event"]["print_paused"] = json!(paused);
        alert["print"]["filename"] = json!(FILE);
        alert["print"]["started_at"] =
            json!(printobserver_core::unix_seconds(self.clock.now()) - PRINT_TIME_S);
        let status = reqwest::Client::new()
            .post(format!("{}?token={SECRET}", self.server().ingress_url()))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(alert.to_string())
            .send()
            .await
            .expect("the ingress answers")
            .status();
        assert_eq!(status, reqwest::StatusCode::ACCEPTED);
        let pass = self
            .agent
            .issued(issued + 1)
            .await
            .pop()
            .expect("the alert's turn was issued a pass");
        let opened = (presenting(&pass.credential), pass.session_name);
        *turn = Some(opened.clone());
        opened
    }

    /// The print's events of one kind, oldest first.
    pub async fn events(&self, kind: &str) -> Vec<Value> {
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
    pub async fn until(&self, kind: &str, count: usize) -> Vec<Value> {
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

    /// Wait until the scripted printer has received `count` nozzle targets
    /// and speeds, answering them all.
    pub async fn until_received(&self, count: usize) -> Vec<HeatOrSpeed> {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let received = self.octoprint.heat_and_speed();
            if received.len() >= count {
                return received;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the printer received only {received:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The nozzle target the scripted printer holds now.
    pub fn nozzle(&self) -> f64 {
        self.octoprint.reported_targets().0
    }

    /// Send the printer a line through `OctoPrint`'s own command endpoint, as
    /// a client other than printobserver does.
    pub fn sent_by_a_client(&self, line: &str) {
        Terminal::new(self.config.octoprint.clone())
            .send(line)
            .expect("the command endpoint takes the line");
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.agent.release_turns();
    }
}

/// Start a server over the configuration, reading this clock, its printer the
/// scripted `OctoPrint` the configuration names.
async fn started_over(
    config: &ServerConfig,
    clock: &Arc<SteppedClock>,
    agent: &Arc<StandInAgent>,
    refused: Option<&'static str>,
) -> Running {
    let store = SqliteStore::open(&config.state_dir).expect("the store opens");
    let stores = match refused {
        Some(write) => crate::committing_store::CommitThenFail::refusing_once(store, write),
        None => Stores::of(Arc::new(store)),
    };
    // Boxed so every journey's own future stays small: the server's start is
    // the one large state this bench awaits.
    Box::pin(Server::start_with_clock(
        config.clone(),
        Ports {
            printer: Arc::new(OctoPrintPrinter::new(config.octoprint.clone())),
            stores,
            vision: Arc::new(ObicoVision::new(ObicoVisionConfig::default()).expect("built")),
            agent: Arc::clone(agent) as Arc<dyn printobserver_supervisor_api::SupervisorPort>,
        },
        Arc::clone(clock) as Arc<dyn Clock>,
    ))
    .await
    .expect("the server starts")
}

/// Merge the fields of one JSON object into another.
fn merge(body: &mut Value, fields: Value) {
    if let Value::Object(fields) = fields {
        for (key, value) in fields {
            body[key] = value;
        }
    }
}

/// Grant the agent the nozzle target beside what the journeys' base
/// configuration grants it, as every install template does.
pub fn grant_the_agent_the_nozzle(document: &mut toml::Value) {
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
        "safety.actions.agent",
        words(&[
            "pause",
            "set_feedrate_factor",
            "set_tool_target_c",
            "set_fan_percent",
            "restore_chamber",
            "set_chamber_fan",
        ]),
    );
}

/// What an action's answer decided: `accepted`, or the refusal's name.
#[must_use]
pub fn decided(answer: &Value) -> String {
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

/// `actual` is `expected` degrees (or percent), within a tolerance far below
/// the whole degree the printer is commanded in.
///
/// # Panics
///
/// When the two differ by more than that tolerance, naming `context`.
pub fn assert_c(actual: f64, expected: f64, context: &str) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "expected {expected}, got {actual}: {context}"
    );
}

/// The range a refusal out of bounds allowed, as `[min, max]`.
#[must_use]
pub fn allowed(answer: &Value) -> [f64; 2] {
    let range = &answer["record"]["decision"]["rejected"]["out_of_bounds"]["allowed"];
    [
        range["min"].as_f64().unwrap_or(f64::NAN),
        range["max"].as_f64().unwrap_or(f64::NAN),
    ]
}

/// The nozzle targets among what the printer received, in order.
#[must_use]
pub fn nozzles(received: &[HeatOrSpeed]) -> Vec<f64> {
    received
        .iter()
        .filter_map(|item| match item {
            HeatOrSpeed::Nozzle { target_c } => Some(*target_c),
            HeatOrSpeed::Speed { .. } => None,
        })
        .collect()
}

/// The speeds among what the printer received, in percent, in order.
#[must_use]
pub fn speeds(received: &[HeatOrSpeed]) -> Vec<f64> {
    received
        .iter()
        .filter_map(|item| match item {
            HeatOrSpeed::Speed { percent } => Some(*percent),
            HeatOrSpeed::Nozzle { .. } => None,
        })
        .collect()
}
