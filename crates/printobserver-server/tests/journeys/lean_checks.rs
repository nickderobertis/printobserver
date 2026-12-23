//! Every check is lean, and a quiet one is acknowledged from its answer.
//!
//! The server here is the real composition, configured from each committed
//! install template: the `OctoPrint` adapter against the scripted `OctoPrint`
//! serving a real slice, the durable store, a camera serving a 1920x1080 frame
//! with a mark in each corner, and the real supervisor port and `OneHarness`
//! engine with only the paid provider process replaced: by this crate's
//! responder over `OneHarness`'s published mock harness where a turn acts, and
//! by that published mock harness alone where a journey reads what a harness
//! process received. What a check's turn
//! was handed is read off both sides of the process boundary: the run request
//! the port built, and the arguments and standard input the harness process
//! received — the prompt and the image `OneHarness` attached to it.

use core::time::Duration;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use oneharness_core::domain::lean::ToolClass;
use oneharness_core::io::run::RunRequest;
use printobserver_core::store::Stores;
use printobserver_obico::{ObicoVision, ObicoVisionConfig};
use printobserver_octoprint::OctoPrintPrinter;
use printobserver_octoprint::standin::{JobScript, ScriptedOctoPrint};
use printobserver_oneharness::{EnvAssignment, OneharnessSupervisor, RunRequestObserver, TurnSeam};
use printobserver_server::{Ports, Running, Server, ServerConfig, agent_config};
use printobserver_store_sqlite::SqliteStore;
use printobserver_types::serde_json::{Value, json};
use tempfile::TempDir;

use crate::installed_detector::{INSTALLERS, template};
use crate::printer_stop_fixture::{BUSY_PAUSED_FOR_USER, PARKED, STALL};
use crate::world::{OPERATOR, SECRET, committed_skill, operator_verifier, presenting, set};

/// The real slice the scripted instance serves.
const SLICE: &[u8] = include_bytes!("../fixtures/real-prints/bubbler-guard-and-pad.gcode");

/// The name it is held under.
const FILE: &str = "bubbler-guard-and-pad.gcode";

/// How long a journey waits for something the server does on its own clock.
const PATIENCE: Duration = Duration::from_secs(90);

/// The camera's frame size.
const CAMERA: (u32, u32) = (1920, 1080);

/// The size every check's image is.
const CHECK: (u32, u32) = (1280, 720);

/// How wide each corner's mark is, in camera pixels.
const MARK: u32 = 150;

/// A camera frame: a checkerboard of two greys, which no blank-frame bound
/// reads as a camera showing nothing, with a pure red mark in each corner, so a
/// crop loses a mark and a frame scaled whole keeps all four.
pub(crate) fn marked_frame() -> Vec<u8> {
    marked_frame_of(CAMERA)
}

/// A marked frame of one size.
pub(crate) fn marked_frame_of((width, height): (u32, u32)) -> Vec<u8> {
    let frame = image::RgbImage::from_fn(width, height, |x, y| {
        let left_or_right = x < MARK || x >= width - MARK;
        let top_or_bottom = y < MARK || y >= height - MARK;
        if left_or_right && top_or_bottom {
            image::Rgb([255, 0, 0])
        } else if (x / 40 + y / 40) % 2 == 0 {
            image::Rgb([60, 60, 60])
        } else {
            image::Rgb([190, 190, 190])
        }
    });
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
        .encode_image(&frame)
        .expect("the frame encodes");
    jpeg
}

/// Whether one pixel is the mark's red.
fn red(pixel: image::Rgb<u8>) -> bool {
    let [r, g, b] = pixel.0;
    r > 200 && g < 60 && b < 60
}

/// Hold a check's image to the whole frame scaled: 1280x720, a mark in every
/// corner, and the middle of every edge grey.
pub(crate) fn is_the_whole_frame_scaled(bytes: &[u8], what: &str) {
    let decoded = image::load_from_memory(bytes)
        .unwrap_or_else(|error| panic!("{what} is no image: {error}"))
        .to_rgb8();
    assert_eq!(decoded.dimensions(), CHECK, "{what} is not 1280x720");
    let (width, height) = CHECK;
    let inset = 20;
    for (x, y) in [
        (inset, inset),
        (width - inset, inset),
        (inset, height - inset),
        (width - inset, height - inset),
    ] {
        assert!(
            red(*decoded.get_pixel(x, y)),
            "{what} lost the corner mark at ({x}, {y}): it was cropped"
        );
    }
    for (x, y) in [
        (width / 2, inset),
        (inset, height / 2),
        (width / 2, height / 2),
    ] {
        assert!(
            !red(*decoded.get_pixel(x, y)),
            "{what} is marked at ({x}, {y}), where the frame is grey"
        );
    }
}

/// Every run request the port built, in order.
#[derive(Default)]
pub(crate) struct Requests(Mutex<Vec<RunRequest>>);

impl RunRequestObserver for Requests {
    fn built(&self, request: &RunRequest) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(request.clone());
    }
}

impl Requests {
    pub(crate) fn all(&self) -> Vec<RunRequest> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// An assessment the scripted agent answers, as Claude Code streams one: one
/// model call, then the result.
pub(crate) fn streamed(answer: &Value) -> String {
    [
        json!({
            "type": "assistant",
            "session_id": "SID-LEAN",
            "message": {
                "id": "msg_0",
                "model": "claude-test",
                "content": [{ "type": "text", "text": "judging the frame" }],
                "usage": {
                    "input_tokens": 3,
                    "cache_creation_input_tokens": 4_000,
                    "cache_read_input_tokens": 0,
                    "output_tokens": 90,
                },
            },
        }),
        json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "result": answer.to_string(),
            "session_id": "SID-LEAN",
        }),
    ]
    .map(|line| line.to_string())
    .join("\n")
}

/// An assessment answering with a disposition and a reason.
pub(crate) fn answering(disposition: &str, why: &str) -> Value {
    json!({
        "summary": "the walls are going down clean",
        "confidence": "high",
        "should_continue": disposition != "stop",
        "did": "judged the frame",
        "why": why,
        "escalating": false,
        "disposition": disposition,
    })
}

/// Copy one directory tree into another.
pub(crate) fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("the copy's directory is writable");
    for entry in std::fs::read_dir(from).expect("the directory is readable") {
        let path = entry.expect("an entry").path();
        let target = to.join(path.file_name().expect("a file name"));
        if path.is_dir() {
            copy_tree(&path, &target);
        } else {
            std::fs::copy(&path, &target).expect("a file is copyable");
        }
    }
}

/// The configuration `installer`'s template writes, its `[camera]` example
/// taken up and what an operator fills in filled in, written under `root`.
pub(crate) fn configured(
    installer: &str,
    root: &TempDir,
    octoprint: &ScriptedOctoPrint,
    camera_url: &str,
    interval_s: i64,
) -> PathBuf {
    let state = root.path().join("state");
    let text: String = template(installer, &state)
        .lines()
        .map(|line| {
            if line.starts_with("# [camera]") || line.starts_with("# snapshot_url = ") {
                line.trim_start_matches("# ").to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut document: toml::Value = toml::from_str(&text).expect("the template is a document");
    let mut fill = |dotted: &str, value: toml::Value| set(&mut document, dotted, value);
    fill("listen", toml::Value::String("127.0.0.1:0".to_owned()));
    fill("octoprint.url", toml::Value::String(octoprint.base_url()));
    fill(
        "octoprint.api_key",
        toml::Value::String(octoprint.api_key()),
    );
    fill(
        "ingress.shared_secret",
        toml::Value::String(SECRET.to_owned()),
    );
    fill(
        "camera.snapshot_url",
        toml::Value::String(camera_url.to_owned()),
    );
    fill(
        "supervisor.observation_interval_s",
        toml::Value::Integer(interval_s),
    );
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
    std::fs::write(&path, toml::to_string(&document).expect("it renders"))
        .expect("the configuration is writable");
    path
}

/// The agent composed from `config` as the server composes it, its harness the
/// responder scripted to answer `answers` in turn after issuing `actions`, and
/// what watches the run requests it builds.
pub(crate) fn scripted_agent(
    config: &ServerConfig,
    root: &Path,
    answers: &[Value],
    actions: &Value,
) -> (OneharnessSupervisor, Arc<Requests>) {
    let mut composed = agent_config(config).expect("the agent is composed");
    composed.harness_bin = Some(PathBuf::from(env!(
        "CARGO_BIN_EXE_printobserver-server-responder"
    )));
    let mut scripted = vec![
        format!("MOCK_ATTEMPT_FILE={}", root.join("attempts").display()),
        format!(
            "PRINTOBSERVER_RESPONDER_LOG={}",
            root.join("responder.log").display()
        ),
        format!(
            "PRINTOBSERVER_RESPONDER_SEEN={}",
            root.join("seen.json").display()
        ),
        format!("PRINTOBSERVER_RESPONDER_ACTIONS={actions}"),
        format!(
            "PRINTOBSERVER_RESPONDER_HOLD={}",
            root.join("hold").display()
        ),
        format!(
            "MOCK_STDOUT={}",
            streamed(answers.last().expect("an answer"))
        ),
    ];
    for (index, answer) in answers.iter().enumerate() {
        scripted.push(format!("MOCK_STDOUT_{}={}", index + 1, streamed(answer)));
    }
    for assignment in scripted {
        composed
            .harness_env
            .push(EnvAssignment::new(&assignment).expect("an assignment"));
    }
    let requests = Arc::new(Requests::default());
    let agent = OneharnessSupervisor::observed(
        composed,
        TurnSeam {
            requests: Some(Arc::clone(&requests) as Arc<dyn RunRequestObserver>),
            ..TurnSeam::default()
        },
    )
    .expect("the agent opens");
    (agent, requests)
}

/// One server, configured from one installer's template, and what watches it.
struct Lean {
    root: TempDir,
    server: Running,
    octoprint: ScriptedOctoPrint,
    camera: crate::http_host::Host,
    requests: Arc<Requests>,
    client: reqwest::Client,
}

impl Lean {
    /// A server configured from `installer`'s template, its `[camera]` example
    /// taken up and checking every `interval_s` seconds, whose agent answers
    /// each turn in `answers` in turn, the last from then on, after issuing
    /// `actions`.
    async fn open(installer: &str, interval_s: i64, answers: &[Value], actions: &Value) -> Self {
        Self::open_with_frame(installer, interval_s, answers, actions, marked_frame()).await
    }

    /// The same, with a camera answering `frame`.
    async fn open_with_frame(
        installer: &str,
        interval_s: i64,
        answers: &[Value],
        actions: &Value,
        frame: Vec<u8>,
    ) -> Self {
        Self::open_composed(installer, interval_s, frame, |config, root| {
            scripted_agent(config, root, answers, actions)
        })
        .await
    }

    /// A server configured from `installer`'s template, checking every
    /// `interval_s` seconds, its camera answering `frame`, and its agent the one
    /// `agent` composes from its configuration and root.
    async fn open_composed(
        installer: &str,
        interval_s: i64,
        frame: Vec<u8>,
        agent: impl FnOnce(&ServerConfig, &Path) -> (OneharnessSupervisor, Arc<Requests>),
    ) -> Self {
        let root = TempDir::new().expect("a journey's own root");
        let state = root.path().join("state");
        copy_tree(
            committed_skill().parent().expect("the skill's directory"),
            &state.join("skills").join("printobserver"),
        );
        let octoprint = ScriptedOctoPrint::start();
        octoprint.holds_file(FILE, SLICE.to_vec(), 1_000.0);
        let size = i64::try_from(SLICE.len()).expect("a file's size");
        octoprint.reports("Printing", JobScript::printing(FILE, size, size / 2, 600));
        let camera = crate::http_host::image_host(frame).await;

        let path = configured(installer, &root, &octoprint, &camera.url(), interval_s);
        let config = ServerConfig::load(&path)
            .unwrap_or_else(|error| panic!("{installer}'s configuration reads: {error}"));

        let (agent, requests) = agent(&config, root.path());
        let server = Server::start_with(
            config.clone(),
            Ports {
                printer: Arc::new(OctoPrintPrinter::new(config.octoprint.clone())),
                stores: Stores::of(Arc::new(
                    SqliteStore::open(&config.state_dir).expect("the store opens"),
                )),
                vision: Arc::new(ObicoVision::new(ObicoVisionConfig::default()).expect("built")),
                agent: Arc::new(agent) as Arc<dyn printobserver_supervisor_api::SupervisorPort>,
            },
        )
        .await
        .unwrap_or_else(|error| panic!("{installer}'s server starts: {error}"));
        Self {
            root,
            server,
            octoprint,
            camera,
            requests,
            client: presenting(OPERATOR),
        }
    }

    /// One JSON read of the versioned surface, as the operator.
    async fn get(&self, path: &str) -> Value {
        let response = self
            .client
            .get(format!("{}{path}", self.server.base_url()))
            .send()
            .await
            .expect("the server answers");
        let status = response.status();
        let body: Value = response.json().await.expect("a JSON answer");
        assert_eq!(status, reqwest::StatusCode::OK, "{path}: {body}");
        body
    }

    /// The print the scripted job is, once the server has adopted it.
    async fn active(&self) -> String {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            if let Some(active) = self.get("/prints").await["active"].as_str() {
                return active.to_owned();
            }
            assert!(tokio::time::Instant::now() < deadline, "no job was adopted");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The print's events of one kind, oldest first.
    async fn history(&self, print_id: &str, kind: &str) -> Vec<Value> {
        let mut found: Vec<Value> = self
            .get(&format!("/prints/{print_id}/history?limit=1000"))
            .await["events"]
            .as_array()
            .expect("a history answers its events")
            .iter()
            .filter(|event| event["kind"] == json!(kind))
            .cloned()
            .collect();
        found.reverse();
        found
    }

    /// Wait until `count` turns on the print have ended, answered or failed.
    async fn turns_ended(&self, print_id: &str, count: usize) {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let ended = self.history(print_id, "agent_assessment").await.len()
                + self
                    .history(print_id, "port_failure")
                    .await
                    .iter()
                    .filter(|failure| failure["payload"]["site"] == "supervision_turn")
                    .count();
            if ended >= count {
                return;
            }
            if tokio::time::Instant::now() >= deadline {
                let history = self
                    .get(&format!("/prints/{print_id}/history?limit=1000"))
                    .await;
                let events = self.get("/events?limit=50").await;
                panic!("{ended} of {count} turns ended: {history}; every event: {events}");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Post one failure alert about the running job, carrying the camera's
    /// frame, as Obico does.
    async fn alert(&self) {
        let mut alert = crate::world::failure_alert(4211, &self.camera.url());
        alert["print"]["filename"] = json!(FILE);
        let status = reqwest::Client::new()
            .post(format!("{}?token={SECRET}", self.server.ingress_url()))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(alert.to_string())
            .send()
            .await
            .expect("the ingress answers")
            .status();
        assert_eq!(status, reqwest::StatusCode::ACCEPTED);
    }

    /// The extruder stalls and the printer parks at its own screen, while
    /// `OctoPrint` goes on saying `Printing`, as the firmware's terminal lines
    /// say; answers once the server has recorded that stop.
    async fn stalls(&self, print_id: &str) {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while self.octoprint.open_sockets() == 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the push socket opens"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.octoprint
            .pushes_logs(&[STALL, BUSY_PAUSED_FOR_USER, PARKED]);
        while self
            .history(print_id, "printer_stop_reached")
            .await
            .is_empty()
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the server recorded the printer's own stop"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// What the harness process of each run was started with and handed, in
    /// order: each line the responder has finished writing, as one it is still
    /// appending has no newline yet.
    fn seen(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("seen.json.lines"))
            .unwrap_or_default()
            .split_inclusive('\n')
            .filter_map(|line| line.strip_suffix('\n'))
            .map(|line| printobserver_types::serde_json::from_str(line).expect("a document"))
            .collect()
    }

    /// Every context the responder read, in order.
    fn contexts_read(&self) -> Vec<Value> {
        std::fs::read_to_string(self.root.path().join("responder.log"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| printobserver_types::serde_json::from_str::<Value>(line).ok())
            .filter(|done| done["operation"] == "context")
            .map(|done| done["body"]["context"].clone())
            .collect()
    }
}

/// The prompt and the image the harness process was handed on its standard
/// input, as `OneHarness`'s stream-json user frame carries them.
pub(crate) fn handed(seen: &Value) -> (String, Vec<u8>) {
    use base64::Engine as _;

    let stdin = seen["stdin"]
        .as_str()
        .expect("the harness was handed input");
    let frame: Value =
        printobserver_types::serde_json::from_str(stdin.lines().next().expect("one frame"))
            .unwrap_or_else(|error| panic!("the input is no stream-json frame ({error}): {stdin}"));
    let blocks = frame["message"]["content"]
        .as_array()
        .expect("the frame carries content");
    let text = blocks
        .iter()
        .find_map(|block| block["text"].as_str())
        .expect("the frame carries the prompt")
        .to_owned();
    let images: Vec<&Value> = blocks
        .iter()
        .filter(|block| block["type"] == "image")
        .collect();
    assert_eq!(
        images.len(),
        1,
        "a check was handed {} images",
        images.len()
    );
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(
            images[0]["source"]["data"]
                .as_str()
                .expect("the image carries its bytes"),
        )
        .expect("the image's bytes are base64");
    (text, bytes)
}

/// The facts a prompt carries, read from its own section.
fn facts_in(prompt: &str) -> Value {
    let (_, after) = prompt
        .split_once("## The print's facts")
        .unwrap_or_else(|| panic!("the prompt carries no facts:\n{prompt}"));
    let (_, block) = after
        .split_once("```json\n")
        .expect("the facts are a block");
    let (facts, _) = block.split_once("\n```").expect("the block closes");
    printobserver_types::serde_json::from_str(facts).expect("the facts are JSON")
}

/// Hold every field of `facts`, at every depth, to a field `answer` carries:
/// the facts add back nothing the reviewed context answer leaves out.
fn adds_nothing_to(facts: &Value, answer: &Value, at: &str) {
    match (facts, answer) {
        (Value::Object(fields), Value::Object(answered)) => {
            for (name, value) in fields {
                let carried = answered.get(name).unwrap_or_else(|| {
                    panic!("the facts carry `{at}.{name}`, which the context answer does not")
                });
                adds_nothing_to(value, carried, &format!("{at}.{name}"));
            }
        }
        (Value::Array(items), Value::Array(answered)) => {
            for (index, item) in items.iter().enumerate() {
                // An event is matched by its identifier, because a later read
                // carries newer events ahead of those the facts were cut to.
                let carried = match item.get("id") {
                    Some(id) => answered
                        .iter()
                        .find(|carried| carried.get("id") == Some(id)),
                    None => answered.get(index),
                }
                .unwrap_or_else(|| {
                    panic!("the facts carry `{at}[{index}]`, which the context answer does not")
                });
                adds_nothing_to(item, carried, &format!("{at}[{index}]"));
            }
        }
        _ => {}
    }
}

/// One check's run: what the port built, what the harness process was started
/// with and handed, and the context it read.
struct Run {
    request: RunRequest,
    seen: Value,
    read: Value,
}

impl Lean {
    /// Every run so far, in order, that has been built, started and has read
    /// its context.
    fn runs(&self) -> Vec<Run> {
        let requests = self.requests.all();
        let seen = self.seen();
        let read = self.contexts_read();
        // Checks go on while a journey reads, so a run still under way — built
        // but not yet started, or started but not yet read — is not one yet.
        requests
            .into_iter()
            .zip(seen)
            .zip(read)
            .map(|((request, seen), read)| Run {
                request,
                seen,
                read,
            })
            .collect()
    }
}

/// The run of the check on an event of one kind.
fn check_on<'runs>(runs: &'runs [Run], kind: &str) -> &'runs Run {
    find_check_on(runs, kind).unwrap_or_else(|| panic!("no check ran on a {kind}"))
}

/// The run of the check on an event of one kind, if one has run yet.
fn find_check_on<'runs>(runs: &'runs [Run], kind: &str) -> Option<&'runs Run> {
    runs.iter().find(|run| {
        handed(&run.seen)
            .0
            .contains(&format!("\"kind\":\"{kind}\""))
    })
}

/// One check's run, from what the port built and the harness was handed:
/// lean, carrying the facts the context answered and no frame path, and shown
/// the whole frame scaled.
fn is_a_lean_check(run: &Run, installer: &str, stored_frames: &[String]) {
    let Run {
        request,
        seen,
        read,
    } = run;
    assert_eq!(
        request.tool_set,
        Some(vec![ToolClass::Shell, ToolClass::Read]),
        "{installer}"
    );
    assert_eq!(request.load_skills, Some(false), "{installer}");
    assert_eq!(request.load_mcp, Some(false), "{installer}");
    assert!(
        !request
            .passthrough
            .iter()
            .any(|argument| argument == "--tools"),
        "{installer}: the port passed a tool list of its own: {:?}",
        request.passthrough
    );
    let arguments: Vec<&str> = seen["arguments"]
        .as_array()
        .expect("the arguments")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for expected in [
        ["--tools", "Bash", "Read"].as_slice(),
        ["--disable-slash-commands"].as_slice(),
        ["--strict-mcp-config"].as_slice(),
    ] {
        assert!(
            arguments
                .windows(expected.len())
                .any(|window| window == expected),
            "{installer}: the harness was not started with {expected:?}: {arguments:?}"
        );
    }

    let (prompt, image) = handed(seen);
    is_the_whole_frame_scaled(&image, &format!("{installer}'s check image"));
    for stored in stored_frames {
        assert!(
            !prompt.contains(stored.as_str()),
            "{installer}: the prompt names the frame's path {stored}"
        );
    }
    assert!(
        !prompt.contains(".jpg") && !prompt.contains("check-images"),
        "{installer}: the prompt names an image file:\n{prompt}"
    );

    let facts = facts_in(&prompt);
    let events = facts["recent_events"]
        .as_array()
        .expect("the facts carry their events");
    assert!(
        !events
            .iter()
            .any(|event| event["kind"] == "agent_assessment"),
        "{installer}: the facts carry events from before the agent's last answer: {facts}"
    );
    adds_nothing_to(&facts, read, "facts");
    // What the turn is handed beside its facts is not stated in them again:
    // its own event, whole above them, and the image it was handed.
    let (_, after) = prompt
        .split_once("## The event")
        .unwrap_or_else(|| panic!("{installer}: the prompt carries no event:\n{prompt}"));
    let (_, block) = after.split_once("```json\n").expect("the event is a block");
    let (event, _) = block.split_once("\n```").expect("the block closes");
    let event: Value = printobserver_types::serde_json::from_str(event).expect("the event is JSON");
    assert!(
        !events.iter().any(|shown| shown["id"] == event["id"]),
        "{installer}: the facts repeat the turn's own event: {facts}"
    );
    assert_ne!(
        facts.get("newest_event"),
        Some(&event["id"]),
        "{installer}: the facts name the turn's own event as the newest: {facts}"
    );
    assert!(
        facts.get("latest_image").is_none(),
        "{installer}: the facts name the image the turn was handed: {facts}"
    );
    for field in ["layer", "z_mm", "types", "final_z_mm", "minutes_left"] {
        assert!(
            !facts["slicer"][field].is_null(),
            "{installer}: the facts carry no slicer {field}: {facts}"
        );
        assert_eq!(
            facts["slicer"][field], read["slicer"][field],
            "{installer}: the facts' {field} is not the context answer's"
        );
    }
    assert_eq!(
        facts["detector"], read["detector"],
        "{installer}: the facts' detector status is not the context answer's"
    );
}

/// Each install template configures a server whose every check — the
/// scheduled one and an alert's — is a lean run: the shell and file reading
/// alone, no skills and no MCP, translated by `OneHarness` for the harness
/// process; whose prompt carries the print's facts as the context answers them
/// and names no frame; and whose one image is the whole camera frame scaled to
/// 1280x720. A look at the printer answers the frame alike, and the operator's
/// image read serves the stored frame at the camera's size.
#[tokio::test(flavor = "multi_thread")]
async fn every_check_is_lean_and_shown_the_whole_frame_scaled() {
    for installer in INSTALLERS {
        let lean = Lean::open(
            installer,
            1,
            &[answering("continue", "the walls are clean")],
            &json!([{ "operation": "context", "body": {} }]),
        )
        .await;
        let print_id = lean.active().await;
        lean.turns_ended(&print_id, 1).await;
        lean.alert().await;
        let deadline = tokio::time::Instant::now() + PATIENCE;
        // Periodic checks go on every second, so a second run is no sign the
        // alert's own check has started: wait for the run that was handed it.
        while lean
            .history(&print_id, "obico_failure_alert")
            .await
            .is_empty()
            || find_check_on(&lean.runs(), "obico_failure_alert").is_none()
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{installer}: the alert was never checked"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        let mut frames = Vec::new();
        for kind in ["periodic_observation", "obico_failure_alert"] {
            for event in lean.history(&print_id, kind).await {
                let Some(id) = event["image"]["id"].as_str() else {
                    continue;
                };
                let answer = lean.get(&format!("/images/{id}")).await;
                frames.push(answer["path"].as_str().expect("a stored path").to_owned());
            }
        }
        assert!(!frames.is_empty(), "{installer}: no check stored a frame");
        for stored in &frames {
            let size = image::ImageReader::new(Cursor::new(
                std::fs::read(stored).expect("the stored frame reads"),
            ))
            .with_guessed_format()
            .expect("a format")
            .into_dimensions()
            .expect("dimensions");
            assert_eq!(
                size, CAMERA,
                "{installer}: a stored frame is not the camera's size"
            );
        }
        let runs = lean.runs();
        is_a_lean_check(check_on(&runs, "periodic_observation"), installer, &frames);
        is_a_lean_check(check_on(&runs, "obico_failure_alert"), installer, &frames);
        lean.server.stop().await;
    }
}

/// A look with no print named answers the whole frame scaled, as every check is
/// shown it, while the operator's image read serves the frame the camera gave.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_answers_the_whole_frame_scaled_and_the_image_read_the_stored_one() {
    let lean = Lean::open(
        INSTALLERS[0],
        3_600,
        &[answering("continue", "fine")],
        &json!([]),
    )
    .await;
    let look = lean.get("/look").await;
    let path = look["image_path"]
        .as_str()
        .unwrap_or_else(|| panic!("the look answers no frame: {look}"));
    is_the_whole_frame_scaled(
        &std::fs::read(path).expect("the look's frame reads"),
        "the printer look",
    );
    let frame = look["frame"]["id"]
        .as_str()
        .expect("the look's frame record");
    let image = lean.get(&format!("/images/{frame}")).await;
    let stored = std::fs::read(image["path"].as_str().expect("a stored path"))
        .expect("the stored frame reads");
    assert_eq!(
        stored,
        marked_frame(),
        "the image read is not the camera's frame"
    );
    lean.server.stop().await;
}

/// The acknowledgements of one print, oldest first, as `(event, disposition,
/// reason, actor)`.
async fn acknowledgements(lean: &Lean, print_id: &str) -> Vec<(String, String, String, Value)> {
    lean.history(print_id, "action_requested")
        .await
        .iter()
        .map(|event| &event["payload"]["action"])
        .filter(|action| action["action"] == "acknowledge_failure")
        .map(|action| {
            (
                action["event_id"].as_str().unwrap_or_default().to_owned(),
                action["disposition"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                action["reason"].as_str().unwrap_or_default().to_owned(),
                action["actor"].clone(),
            )
        })
        .collect()
}

/// The acknowledgements of one print once there are at least `count`.
///
/// A turn's assessment is written before the acknowledgement its answer
/// makes, so a turn having ended does not yet say its acknowledgement is there.
async fn acknowledgements_reaching(
    lean: &Lean,
    print_id: &str,
    count: usize,
) -> Vec<(String, String, String, Value)> {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let acknowledged = acknowledgements(lean, print_id).await;
        if acknowledged.len() >= count {
            return acknowledged;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{} of {count} acknowledgements were made: {acknowledged:?}",
            acknowledged.len()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// The alerts each turn was about, oldest first.
async fn checked_events(lean: &Lean, print_id: &str) -> Vec<String> {
    lean.history(print_id, "obico_failure_alert")
        .await
        .iter()
        .filter_map(|event| event["id"].as_str())
        .map(ToOwned::to_owned)
        .collect()
}

/// A turn that runs no command is acknowledged from its answer, for each
/// disposition: its event, the answer's disposition and `why`, and the agent in
/// the turn's own session.
#[tokio::test(flavor = "multi_thread")]
async fn a_quiet_turn_is_acknowledged_from_its_answer() {
    let dispositions = ["continue", "watch", "stop"];
    let answers: Vec<Value> = dispositions
        .iter()
        .map(|disposition| answering(disposition, &format!("judged it {disposition}")))
        .collect();
    let lean = Lean::open(INSTALLERS[0], 3_600, &answers, &json!([])).await;
    let print_id = lean.active().await;
    for count in 1..=dispositions.len() {
        lean.alert().await;
        lean.turns_ended(&print_id, count).await;
    }

    let events = checked_events(&lean, &print_id).await;
    let acknowledged = acknowledgements_reaching(&lean, &print_id, dispositions.len()).await;
    assert_eq!(acknowledged.len(), dispositions.len(), "{acknowledged:?}");
    let session = json!({ "agent": { "session_name": format!("print-{print_id}") } });
    for ((event, disposition), (acked, given, reason, actor)) in
        events.iter().zip(dispositions).zip(&acknowledged)
    {
        assert_eq!(
            acked, event,
            "an acknowledgement is not of its turn's event"
        );
        assert_eq!(given, disposition);
        assert_eq!(reason, &format!("judged it {disposition}"));
        assert_eq!(
            actor, &session,
            "the acknowledgement is not the turn's agent's"
        );
    }
    lean.server.stop().await;
}

/// A person's request taken while a turn runs, and so recorded before that
/// turn's answer, is in the next turn's facts, which leave out the look that
/// turn took itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_persons_request_during_a_turn_reaches_the_next_turns_facts() {
    let lean = Lean::open(
        INSTALLERS[0],
        3_600,
        &[answering("watch", "judged it")],
        &json!([{ "operation": "look", "body": {} }]),
    )
    .await;
    let print_id = lean.active().await;
    let hold = lean.root.path().join("hold");
    std::fs::write(&hold, b"").expect("the hold is writable");
    lean.alert().await;
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while lean.seen().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "no turn started");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let path = printobserver_server::operation("set_fan_percent")
        .expect("`set_fan_percent` is served")
        .path
        .replace("{print_id}", &print_id);
    let asked = lean
        .client
        .post(format!("{}{path}", lean.server.base_url()))
        .json(&json!({
            "percent": 80.0,
            "reason": "a person turned the fan up",
            "actor": "operator",
        }))
        .send()
        .await
        .expect("the server answers");
    assert!(asked.status().is_success(), "{}", asked.status());
    std::fs::remove_file(&hold).expect("the hold is removable");
    lean.turns_ended(&print_id, 1).await;

    let persons = |event: &Value| {
        event["kind"] == "action_requested" && event["payload"]["actor"] == "operator"
    };
    let requested = lean.history(&print_id, "action_requested").await;
    let person = requested
        .iter()
        .find(|event| persons(event))
        .expect("the person's request is recorded");
    let answer = &lean.history(&print_id, "agent_assessment").await[0];
    assert!(
        person["received_at"].as_str() < answer["received_at"].as_str(),
        "the request was not taken during the turn: {person} {answer}"
    );
    assert!(
        !lean.history(&print_id, "camera_look").await.is_empty(),
        "the turn took no look"
    );

    lean.alert().await;
    lean.turns_ended(&print_id, 2).await;
    let (prompt, _) = handed(&lean.seen()[1]);
    let facts = facts_in(&prompt);
    let events = facts["recent_events"]
        .as_array()
        .expect("the facts carry their events");
    assert!(
        events.iter().any(persons),
        "the person's request is not in the next turn's facts: {facts}"
    );
    for left_out in ["camera_look", "agent_assessment"] {
        assert!(
            !events.iter().any(|event| event["kind"] == left_out),
            "the facts carry a `{left_out}` the agent already saw: {facts}"
        );
    }
    lean.server.stop().await;
}

/// A turn that acknowledged its event by command leaves that acknowledgement
/// alone, and its answer adds none.
#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_acknowledged_by_command_leaves_only_its_own() {
    let lean = Lean::open(
        INSTALLERS[0],
        3_600,
        &[answering("stop", "the answer's own reason")],
        &json!([
            { "operation": "look", "body": {} },
            {
                "operation": "acknowledge_failure",
                "body": {
                    "event_id": "{event_id}",
                    "disposition": "watch",
                    "reason": "acknowledged by command",
                },
            },
        ]),
    )
    .await;
    let print_id = lean.active().await;
    // A print's turns run one at a time, so once a second turn has ended the
    // first one's record is whole, and an acknowledgement its answer made
    // late would be there to see.
    for count in 1..=2 {
        lean.alert().await;
        lean.turns_ended(&print_id, count).await;
    }

    let events = checked_events(&lean, &print_id).await;
    let first: Vec<_> = acknowledgements(&lean, &print_id)
        .await
        .into_iter()
        .filter(|(event, ..)| *event == events[0])
        .collect();
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0].1, "watch");
    assert_eq!(first[0].2, "acknowledged by command");
    lean.server.stop().await;
}

/// An answer with no valid disposition is refused: the turn is recorded as
/// failed naming the field, and nothing is acknowledged.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_without_a_valid_disposition_is_refused() {
    let mut invalid = answering("continue", "fine");
    invalid["disposition"] = json!("carry on");
    let lean = Lean::open(INSTALLERS[0], 3_600, &[invalid], &json!([])).await;
    let print_id = lean.active().await;
    lean.alert().await;
    lean.turns_ended(&print_id, 1).await;

    let failures: Vec<Value> = lean
        .history(&print_id, "port_failure")
        .await
        .into_iter()
        .filter(|failure| failure["payload"]["site"] == "supervision_turn")
        .collect();
    assert_eq!(failures.len(), 1, "{failures:?}");
    let detail = failures[0]["payload"]["detail"]
        .as_str()
        .unwrap_or_default();
    assert!(detail.contains("disposition"), "{detail}");
    assert!(lean.history(&print_id, "agent_assessment").await.is_empty());
    assert!(acknowledgements(&lean, &print_id).await.is_empty());
    lean.server.stop().await;
}

/// A camera frame that already fits a check is shown as stored: a look answers
/// the stored frame's own path, holding the camera's bytes, and makes no copy.
#[tokio::test(flavor = "multi_thread")]
async fn a_frame_that_already_fits_is_shown_as_stored() {
    let fitting = marked_frame_of(CHECK);
    let lean = Lean::open_with_frame(
        INSTALLERS[0],
        3_600,
        &[answering("continue", "fine")],
        &json!([]),
        fitting.clone(),
    )
    .await;
    let look = lean.get("/look").await;
    let shown = look["image_path"]
        .as_str()
        .unwrap_or_else(|| panic!("the look answers no frame: {look}"));
    let frame = look["frame"]["id"]
        .as_str()
        .expect("the look's frame record");
    let stored = lean.get(&format!("/images/{frame}")).await;
    assert_eq!(
        Some(shown),
        stored["path"].as_str(),
        "a fitting frame was copied"
    );
    assert_eq!(std::fs::read(shown).expect("the frame reads"), fitting);
    lean.server.stop().await;
}

/// Whether a decoded image carries the red mark in each of its four corners.
fn marked_in_every_corner(image: &image::RgbImage) -> bool {
    let (width, height) = image.dimensions();
    let inset = 10;
    [
        (inset, inset),
        (width - inset, inset),
        (inset, height - inset),
        (width - inset, height - inset),
    ]
    .into_iter()
    .all(|(x, y)| red(*image.get_pixel(x, y)))
}

/// A frame of another shape than a check's is scaled whole to fit it, its
/// shape kept and every corner in the image; a second check of the same stored
/// frame is shown the image the first made, without making it again.
#[test]
fn a_frame_of_any_shape_is_scaled_whole_once_and_reused() {
    use printobserver_core::CheckImages as _;

    let root = TempDir::new().expect("a journey's own root");
    let stored = root.path().join("images").join("01").join("digest");
    std::fs::create_dir_all(stored.parent().expect("a directory")).expect("the image directory");
    std::fs::write(&stored, marked_frame_of((2400, 1800))).expect("the stored frame");
    let images = printobserver_server::WholeFrames::under(root.path());

    let shown = images
        .check_image(None, &stored)
        .expect("a check image is made");
    assert_ne!(
        shown, stored,
        "a frame larger than a check's was not scaled"
    );
    let decoded = image::load_from_memory(&std::fs::read(&shown).expect("the image reads"))
        .expect("the check image decodes")
        .to_rgb8();
    assert_eq!(
        decoded.dimensions(),
        (960, 720),
        "the frame's shape was not kept"
    );
    assert!(marked_in_every_corner(&decoded), "the frame was cropped");

    // What a later check is shown is the image already made, read as it is.
    std::fs::write(&shown, b"made once").expect("the made image is writable");
    let again = images
        .check_image(None, &stored)
        .expect("the image is shown again");
    assert_eq!(again, shown);
    assert_eq!(std::fs::read(&again).expect("it reads"), b"made once");
}

/// A frame that cannot be read, or a check image that cannot be written, is
/// refused naming which: what core then shows the check is the stored frame.
#[test]
fn a_check_image_that_cannot_be_made_is_refused_naming_why() {
    use printobserver_core::CheckImages as _;

    let root = TempDir::new().expect("a journey's own root");
    let images = printobserver_server::WholeFrames::under(root.path());
    let missing = root.path().join("images").join("02").join("gone");
    let refused = images
        .check_image(None, &missing)
        .expect_err("a frame that is not there was made into an image");
    assert!(refused.contains("is unreadable"), "{refused}");

    let stored = root.path().join("frame.jpg");
    std::fs::write(&stored, marked_frame_of(CAMERA)).expect("the stored frame");
    std::fs::write(
        root.path()
            .join(printobserver_server::CHECK_IMAGES_DIRECTORY),
        b"a file where the directory goes",
    )
    .expect("the blocking file");
    let refused = images
        .check_image(None, &stored)
        .expect_err("an image was written where no directory can be");
    assert!(refused.contains("cannot be"), "{refused}");
}

/// A server whose check images cannot be written shows a look the stored
/// frame, at the camera's size, rather than nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_whose_check_image_cannot_be_made_is_shown_the_stored_frame() {
    let lean = Lean::open(
        INSTALLERS[0],
        3_600,
        &[answering("continue", "fine")],
        &json!([]),
    )
    .await;
    std::fs::write(
        lean.root
            .path()
            .join("state")
            .join(printobserver_server::CHECK_IMAGES_DIRECTORY),
        b"a file where the directory goes",
    )
    .expect("the blocking file");
    let look = lean.get("/look").await;
    let shown = look["image_path"]
        .as_str()
        .unwrap_or_else(|| panic!("the look answers no frame: {look}"));
    let frame = look["frame"]["id"]
        .as_str()
        .expect("the look's frame record");
    let stored = lean.get(&format!("/images/{frame}")).await;
    assert_eq!(Some(shown), stored["path"].as_str());
    assert_eq!(
        std::fs::read(shown).expect("the frame reads"),
        marked_frame()
    );
    lean.server.stop().await;
}

/// A stored frame whose bytes are no image — a file damaged on disk, since the
/// camera's own frames are refused undecoded before they are stored — cannot
/// be made a check image: the refusal says why, nothing is written, and the
/// check is left to show the stored frame.
#[test]
fn a_stored_frame_that_is_no_image_is_refused_and_leaves_nothing() {
    use printobserver_core::CheckImages as _;

    let root = TempDir::new().expect("a journey's own root");
    let stored = root.path().join("frame.jpg");
    std::fs::write(&stored, b"these bytes are no image").expect("the stored frame");
    let refused = printobserver_server::WholeFrames::under(root.path())
        .check_image(None, &stored)
        .expect_err("bytes that are no image were made into one");
    assert!(!refused.is_empty());
    assert!(
        !root
            .path()
            .join(printobserver_server::CHECK_IMAGES_DIRECTORY)
            .exists(),
        "a refused frame left a check image behind"
    );
}

/// The probe, run with arguments it cannot read, says which on its error stream,
/// prints nothing on its output and exits 2; one whose configuration cannot be
/// loaded exits 1, naming why.
#[test]
fn the_probe_refuses_what_it_cannot_run_naming_why() {
    let root = TempDir::new().expect("a journey's own root");
    let probe = |arguments: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_printobserver-server-probe"))
            .args(arguments)
            .output()
            .expect("the probe runs")
    };
    let missing = root.path().join("absent.toml");
    let missing = missing.to_str().expect("a path");
    for (arguments, said) in [
        (vec![], "--config is required"),
        (vec!["--config", missing], "--session is required"),
        (
            vec!["--config", missing, "--session", "s", "--colour", "red"],
            "is no option",
        ),
        (
            vec!["--config", missing, "--config", missing],
            "is given twice",
        ),
        (vec!["--config", missing, "--session", ""], "takes a value"),
        (
            vec!["--config", missing, "--no-system", "--no-system"],
            "--no-system is given twice",
        ),
        (
            vec![
                "--config",
                missing,
                "--session",
                "s",
                "--prompt",
                "p",
                "--no-system",
                "--image",
                missing,
            ],
            "takes no --image",
        ),
        (
            vec![
                "--config",
                missing,
                "--compact-print",
                "p",
                "--session",
                "s",
            ],
            "takes no --session, --prompt, --image or --no-system",
        ),
        (
            vec!["--config", missing, "--compact-print", "not-a-print"],
            "--compact-print not-a-print is no print",
        ),
    ] {
        let done = probe(&arguments);
        assert_eq!(done.status.code(), Some(2), "{arguments:?}");
        assert!(done.stdout.is_empty(), "{arguments:?} printed an answer");
        let stderr = String::from_utf8_lossy(&done.stderr);
        assert!(stderr.contains(said), "{arguments:?}: {stderr}");
    }
    for arguments in [
        vec!["--config", missing, "--session", "s", "--prompt", "p"],
        vec![
            "--config",
            missing,
            "--compact-print",
            "01a20510-3f62-7c81-afe6-af9b8e1a2d0d",
        ],
    ] {
        let done = probe(&arguments);
        assert_eq!(done.status.code(), Some(1), "{arguments:?}");
        assert!(done.stdout.is_empty(), "{arguments:?}");
        assert!(String::from_utf8_lossy(&done.stderr).contains("absent.toml"));
    }

    // A usage file it cannot read stops it before it reads any configuration.
    let unread = root.path().join("no-usage.txt");
    let unread = unread.to_str().expect("a path");
    let done = probe(&[
        "--config",
        missing,
        "--session",
        "s",
        "--prompt",
        "p",
        "--usage",
        unread,
    ]);
    assert_eq!(done.status.code(), Some(1));
    assert!(done.stdout.is_empty(), "it printed an answer");
    let stderr = String::from_utf8_lossy(&done.stderr);
    assert!(
        stderr.contains("no-usage.txt is unreadable") && !stderr.contains("absent.toml"),
        "{stderr}"
    );
}

/// A responder handed standard input it cannot read whole stops saying so,
/// rather than acting on part of a prompt.
#[test]
fn the_responder_refuses_input_it_cannot_read() {
    use std::io::Write as _;

    let mut responder =
        std::process::Command::new(env!("CARGO_BIN_EXE_printobserver-server-responder"))
            .args(["--input-format", "stream-json"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the responder starts");
    responder
        .stdin
        .take()
        .expect("its standard input is piped")
        .write_all(&[0xff, 0xfe, 0x00])
        .expect("the input is written");
    let done = responder.wait_with_output().expect("the responder ends");
    assert_eq!(done.status.code(), Some(1));
    assert!(done.stdout.is_empty(), "it answered");
    let stderr = String::from_utf8_lossy(&done.stderr);
    assert!(
        stderr.contains("its standard input could not be read"),
        "{stderr}"
    );
}

/// A check image that cannot be written into its directory is refused naming
/// why, and leaves no partial image behind.
#[cfg(unix)]
#[test]
fn a_check_image_that_cannot_be_written_is_refused_and_leaves_nothing() {
    use std::os::unix::fs::PermissionsExt as _;

    use printobserver_core::CheckImages as _;

    let root = TempDir::new().expect("a journey's own root");
    let stored = root.path().join("frame.jpg");
    std::fs::write(&stored, marked_frame_of(CAMERA)).expect("the stored frame");
    let directory = root
        .path()
        .join(printobserver_server::CHECK_IMAGES_DIRECTORY);
    std::fs::create_dir_all(&directory).expect("the check images' directory");
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o555))
        .expect("the directory is made read-only");

    let refused = printobserver_server::WholeFrames::under(root.path())
        .check_image(None, &stored)
        .expect_err("an image was written into a read-only directory");
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o755))
        .expect("the directory is made writable again");
    assert!(refused.contains("cannot be written"), "{refused}");
    assert_eq!(
        std::fs::read_dir(&directory)
            .expect("the directory reads")
            .count(),
        0,
        "a partial image was left behind"
    );
}

/// A check image written and then refused its place is refused naming why, and
/// what was written beside it is taken away rather than left for a reader.
#[test]
fn a_check_image_refused_its_place_leaves_no_partial_image() {
    use printobserver_core::CheckImages as _;

    let root = TempDir::new().expect("a journey's own root");
    let stored = root.path().join("01").join("digest");
    std::fs::create_dir_all(stored.parent().expect("a directory")).expect("the image directory");
    std::fs::write(&stored, marked_frame_of(CAMERA)).expect("the stored frame");
    // A directory, not empty, where the scaled image would be put.
    let directory = root
        .path()
        .join(printobserver_server::CHECK_IMAGES_DIRECTORY);
    let taken = directory.join(format!("01-digest-{}x{}.jpg", CHECK.0, CHECK.1));
    std::fs::create_dir_all(taken.join("occupied")).expect("the occupied place");

    let refused = printobserver_server::WholeFrames::under(root.path())
        .check_image(None, &stored)
        .expect_err("an image was put where a directory stands");
    assert!(refused.contains("cannot be written"), "{refused}");
    let left: Vec<String> = std::fs::read_dir(&directory)
        .expect("the directory reads")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        left,
        [format!("01-digest-{}x{}.jpg", CHECK.0, CHECK.1)],
        "{left:?}"
    );
}

/// What one run of the harness was handed on its standard input, as text.
fn stdin_of(seen: &Value) -> String {
    seen["stdin"].as_str().unwrap_or_default().to_owned()
}

/// An answer of `stop` on a printing print, from a turn that asked for no
/// pause, is refused once in the same session, naming the command that stops a
/// print; when the answer to that is `stop` again, the print's history says
/// the agent judged it should stop and stopped nothing. A turn that paused
/// and answers `stop` is neither refused nor written down so.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_that_stopped_nothing_is_refused_once_then_written_down() {
    let unacted = Lean::open(
        INSTALLERS[0],
        3_600,
        &[
            answering("stop", "the part moved"),
            answering("stop", "the part moved"),
        ],
        &json!([]),
    )
    .await;
    let print_id = unacted.active().await;
    unacted.alert().await;
    unacted.turns_ended(&print_id, 1).await;
    let deadline = tokio::time::Instant::now() + PATIENCE;
    let written = loop {
        let written = unacted.history(&print_id, "agent_stop_unacted").await;
        if !written.is_empty() {
            break written;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the unacted stop was never written down"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let alerted = unacted.history(&print_id, "obico_failure_alert").await;
    assert_eq!(written.len(), 1);
    assert_eq!(written[0]["payload"]["event_id"], alerted[0]["id"]);
    assert_eq!(
        written[0]["payload"]["summary"],
        "the walls are going down clean"
    );
    let seen = unacted.seen();
    assert_eq!(seen.len(), 2, "the stop was refused once, in the same turn");
    let refused = stdin_of(&seen[1]);
    assert!(
        refused.contains("an answer stops nothing") && refused.contains("printobserver pause"),
        "{refused}"
    );
    assert!(
        !stdin_of(&seen[0]).contains("an answer stops nothing"),
        "the first run was refused before it answered"
    );
    unacted.server.stop().await;

    let paused = Lean::open(
        INSTALLERS[0],
        3_600,
        &[answering("stop", "the part moved")],
        &json!([{ "operation": "pause", "body": { "reason": "the part moved" } }]),
    )
    .await;
    let print_id = paused.active().await;
    paused.alert().await;
    paused.turns_ended(&print_id, 1).await;
    let requested = paused.history(&print_id, "action_requested").await;
    assert!(
        requested
            .iter()
            .any(|event| event["payload"]["action"]["action"] == "pause"),
        "the turn asked for its pause: {requested:?}"
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(paused.seen().len(), 1, "a turn that paused was not refused");
    assert!(
        paused
            .history(&print_id, "agent_stop_unacted")
            .await
            .is_empty(),
        "a stop that paused was written down as stopping nothing"
    );
    paused.server.stop().await;
}

/// At the printer's own stop, which the server recorded, `OctoPrint` goes on
/// saying `Printing` while the firmware holds the print at its screen: an
/// answer of `stop` there, from a turn that asked for no pause, is taken as it
/// was given — not refused, not written down as stopping nothing — and its
/// words stand in the print's history for the person. `OctoPrint` is sent no
/// pause. The refusal still fires while the print truly runs:
/// [`a_stop_that_stopped_nothing_is_refused_once_then_written_down`].
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_at_the_printers_own_stop_is_taken_without_a_pause() {
    let held = Lean::open(
        INSTALLERS[0],
        3_600,
        &[answering(
            "stop",
            "the printer stopped itself and holds at its screen; the camera view moved",
        )],
        &json!([]),
    )
    .await;
    let print_id = held.active().await;
    held.stalls(&print_id).await;
    held.alert().await;
    held.turns_ended(&print_id, 1).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let seen = held.seen();
    assert_eq!(
        seen.len(),
        1,
        "the stop at the printer's own stop was refused"
    );
    assert!(
        !stdin_of(&seen[0]).contains("an answer stops nothing"),
        "the run was refused before it answered"
    );
    let assessed = held.history(&print_id, "agent_assessment").await;
    assert_eq!(assessed.len(), 1, "{assessed:?}");
    let assessment = &assessed[0]["payload"]["assessment"];
    assert_eq!(assessment["disposition"], "stop", "{assessment}");
    assert_eq!(
        assessment["why"],
        "the printer stopped itself and holds at its screen; the camera view moved",
        "{assessment}"
    );
    assert!(
        held.history(&print_id, "agent_stop_unacted")
            .await
            .is_empty(),
        "a stop the printer already holds was written down as stopping nothing"
    );
    assert!(
        held.octoprint
            .job_requests()
            .iter()
            .all(|request| request["command"] != "pause"),
        "OctoPrint was sent a pause: {:?}",
        held.octoprint.job_requests()
    );
    held.server.stop().await;
}

/// The agent composed from `config` as the server composes it, its harness
/// process `OneHarness`'s published mock harness alone, answering `answers` in
/// turn and appending what each of its processes received — its arguments, all
/// of its standard input and every file an argument named — to `log`.
fn mocked_agent(
    config: &ServerConfig,
    root: &Path,
    answers: &[Value],
    log: &Path,
) -> (OneharnessSupervisor, Arc<Requests>) {
    let mut composed = agent_config(config).expect("the agent is composed");
    composed.harness_bin = Some(PathBuf::from(env!(
        "CARGO_BIN_EXE_printobserver-server-mock-harness"
    )));
    let mut scripted = vec![
        format!("MOCK_ATTEMPT_FILE={}", root.join("attempts").display()),
        format!("MOCK_INVOCATION_LOG={}", log.display()),
        format!(
            "MOCK_STDOUT={}",
            streamed(answers.last().expect("an answer"))
        ),
    ];
    for (index, answer) in answers.iter().enumerate() {
        scripted.push(format!("MOCK_STDOUT_{}={}", index + 1, streamed(answer)));
    }
    for assignment in scripted {
        composed
            .harness_env
            .push(EnvAssignment::new(&assignment).expect("an assignment"));
    }
    let requests = Arc::new(Requests::default());
    let agent = OneharnessSupervisor::observed(
        composed,
        TurnSeam {
            requests: Some(Arc::clone(&requests) as Arc<dyn RunRequestObserver>),
            ..TurnSeam::default()
        },
    )
    .expect("the agent opens");
    (agent, requests)
}

/// The prompt text of the first stream-json frame a harness process read, and
/// how many images that frame carried.
fn frame_text(stdin: &str) -> (String, usize) {
    let frame: Value = stdin
        .lines()
        .next()
        .and_then(|line| printobserver_types::serde_json::from_str(line).ok())
        .unwrap_or(Value::Null);
    let blocks = frame["message"]["content"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let text = blocks
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let images = blocks
        .iter()
        .filter(|block| block["type"] == "image")
        .count();
    (text, images)
}

/// Every check — the scheduled one and an alert's — replaces Claude Code's own
/// system prompt with the skill and the tool framing, rather than appending to
/// it, and is held to the assessment schema by `OneHarness`, which hands Claude
/// Code the schema beside the check's image under stream-json. The prompt asks
/// for no schema itself. Each check's first answer here is out of the schema:
/// `OneHarness` asks again under the check's one run request, and the check
/// records the conforming answer that follows. The port asks again for nothing.
/// What each harness process received is read from the published mock
/// harness's own record of it.
#[tokio::test(flavor = "multi_thread")]
async fn every_check_replaces_the_harness_prompt_and_is_held_to_the_schema_by_oneharness() {
    // Each check is asked twice: first out of the schema, then conforming, so
    // every check's attempts are one pair of answers.
    let out_of_schema = json!({ "summary": "no disposition" });
    let answers: Vec<Value> = (0..200)
        .flat_map(|_| {
            [
                out_of_schema.clone(),
                answering("continue", "the frame is clean"),
            ]
        })
        .collect();
    let log = TempDir::new().expect("a log's own directory");
    let invocations = log.path().join("invocations.jsonl");
    // The next turn takes the newest event waiting and lists the older ones
    // beside it, so an alert reaching a running turn with a scheduled
    // observation behind it would be checked as that observation's situation
    // rather than as an event of its own. Observations come an interval after
    // the server starts and after each round, so posting the alert the moment
    // the first check ends leaves it the next turn alone unless the test stalls
    // for two intervals.
    let lean = Lean::open_composed(INSTALLERS[0], 10, marked_frame(), |config, root| {
        mocked_agent(config, root, &answers, &invocations)
    })
    .await;
    let print_id = lean.active().await;
    lean.turns_ended(&print_id, 1).await;
    lean.alert().await;
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while !std::fs::read_to_string(&invocations)
        .unwrap_or_default()
        .contains("obico_failure_alert")
        || lean.history(&print_id, "agent_assessment").await.len() < 2
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the alert was never checked"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Each check recorded the conforming answer OneHarness asked again for.
    for answered in lean.history(&print_id, "agent_assessment").await {
        assert_eq!(
            answered["payload"]["assessment"]["why"], "the frame is clean",
            "{answered}"
        );
    }
    let failures = lean.history(&print_id, "port_failure").await;
    assert!(failures.is_empty(), "a check failed: {failures:?}");
    lean.server.stop().await;

    let requests = lean.requests.all();
    let schema: Value = printobserver_types::serde_json::from_str(
        &std::fs::read_to_string(requests[0].schema.as_ref().expect("a schema path"))
            .expect("the schema reads"),
    )
    .expect("the schema is JSON");
    let skill = printobserver_oneharness::skill_prose(
        &std::fs::read_to_string(committed_skill()).expect("the skill reads"),
    )
    .expect("the skill's frontmatter closes")
    .to_owned();
    let system = format!("{skill}\n\n{}", printobserver_oneharness::TOOL_FRAMING);

    let received: Vec<Value> = std::fs::read_to_string(&invocations)
        .expect("the mock harness recorded its processes")
        .lines()
        .map(|line| printobserver_types::serde_json::from_str(line).expect("a record"))
        .collect();
    // The server stopped with the next check's request perhaps built and its
    // process not yet started, or started and not yet asked again.
    assert!(
        (2 * requests.len() - 2..=2 * requests.len()).contains(&received.len()),
        "{} run requests are not two harness processes each: the port asked again itself, \
         or OneHarness did not ({} processes)",
        requests.len(),
        received.len()
    );
    let kinds: Vec<&str> = received
        .iter()
        .enumerate()
        .filter_map(|(index, run)| received_as_oneharness_hands_it(index, run, &system, &schema))
        .collect();
    assert!(
        kinds.contains(&"periodic_observation") && kinds.contains(&"obico_failure_alert"),
        "the scheduled check and the alert's were not both among the runs: {kinds:?}"
    );
}

/// Hold what harness process `index` received to what `OneHarness` hands
/// Claude Code for a check: the replacing system-prompt flag carrying
/// `system`, no appending one, `schema` on `--json-schema` under stream-json —
/// and, for a check's own run, the committed prompt with no schema in it and the
/// check's one image, or, for the attempt after it, `OneHarness`'s re-ask. A
/// check's own run answers the kind of event it checked.
fn received_as_oneharness_hands_it(
    index: usize,
    run: &Value,
    system: &str,
    schema: &Value,
) -> Option<&'static str> {
    let arguments: Vec<&str> = run["argv"]
        .as_array()
        .expect("the arguments")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let after = |flag: &str| {
        arguments
            .windows(2)
            .find(|pair| pair[0] == flag)
            .map(|pair| pair[1])
    };
    assert!(
        !arguments
            .iter()
            .any(|argument| argument.starts_with("--append-system-prompt")),
        "harness process {index} was handed an appending flag: {arguments:?}"
    );
    let file = after("--system-prompt-file")
        .unwrap_or_else(|| panic!("harness process {index} got no replacing flag: {arguments:?}"));
    assert_eq!(
        run["files"][file].as_str(),
        Some(system),
        "harness process {index}'s system prompt is not the skill and the tool framing"
    );
    let handed = after("--json-schema")
        .unwrap_or_else(|| panic!("process {index} got no --json-schema: {arguments:?}"));
    assert_eq!(
        printobserver_types::serde_json::from_str::<Value>(handed)
            .expect("the handed schema is JSON"),
        *schema,
        "harness process {index} was handed another schema"
    );
    assert_eq!(
        after("--output-format"),
        Some("stream-json"),
        "harness process {index} ran outside stream-json: {arguments:?}"
    );
    let (text, images) = frame_text(run["stdin"].as_str().unwrap_or_default());
    if index % 2 == 1 {
        // OneHarness's own re-ask, naming what the answer lacked.
        assert!(
            text.contains("Your previous response did not conform to the required JSON Schema")
                && text.contains("disposition"),
            "process {index} was not OneHarness asking again for the schema:\n{text}"
        );
        return None;
    }
    {
        // A check's own run: the committed prompt, asking for no schema,
        // with the check's image.
        assert!(
            text.starts_with("# One supervision turn"),
            "process {index} is no check's prompt:\n{text}"
        );
        assert!(
            !text.contains("JSON Schema") && !text.contains("\"$schema\""),
            "harness process {index}'s prompt asks for a schema:\n{text}"
        );
        assert_eq!(images, 1, "check run {index} carried {images} images");
        // The event the check was handed comes first in its prompt.
        let (_, after) = text.split_once("\"kind\":\"")?;
        let (kind, _) = after.split_once('"')?;
        ["periodic_observation", "obico_failure_alert"]
            .into_iter()
            .find(|known| *known == kind)
    }
}
