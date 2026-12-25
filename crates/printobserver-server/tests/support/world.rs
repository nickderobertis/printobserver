//! What every journey here drives: a real server, over a real HTTP client.
//!
//! Nothing below stands in for the layer under test. The router, the policy,
//! the store, the ingress and the vision adapter are the real ones; the two
//! things a journey supplies are the external systems on the far side of a
//! port — the machine and the supervising agent — and the real ones are what
//! this crate's integration tier runs against.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use printobserver_core::store::Stores;
use printobserver_core::{Clock, SystemClock};
use printobserver_obico::{ObicoVision, ObicoVisionConfig};
use printobserver_server::{Ports, Running, Server, ServerConfig};
use printobserver_store_sqlite::SqliteStore;
use printobserver_types::{PrintId, serde_json};
use tempfile::TempDir;

use crate::agent::StandInAgent;
use crate::printer::RecordingPrinter;

/// The shared secret every journey's ingress requires.
pub const SECRET: &str = "a-shared-secret-nothing-else-knows";

/// The file the configuration is written to under a journey's own root.
pub const CONFIG_FILE: &str = "config.toml";

/// The operator credential every journey's server admits: the base
/// configuration names its verifier, as an operator who ran
/// `printobserver credential issue` puts it there, and nothing the server
/// writes carries the credential itself.
pub const OPERATOR: &str = "a-journeys-own-operator-credential-K4m8Qz2Vx7wR";

/// The `api.credential_verifier` line that admits [`OPERATOR`].
#[must_use]
pub fn operator_verifier() -> String {
    printobserver_server::CredentialVerifier::of(OPERATOR).to_string()
}

/// The committed skill, `skills/printobserver/SKILL.md`: the Agent Skill an
/// installed host takes from `gh skill install`, read here from the tree.
#[must_use]
pub fn committed_skill() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("skills")
        .join("printobserver")
        .join("SKILL.md")
}

/// One configuration document, in the shape the file takes.
///
/// Built from values rather than from a string, so a journey that makes one
/// field unacceptable changes that field and nothing else.
///
/// # Panics
///
/// Panics when the base configuration written here is not a TOML document.
#[must_use]
pub fn document(root: &Path, octoprint_url: &str) -> toml::Value {
    let text = format!(
        r#"
state_dir = {state}
listen = "127.0.0.1:0"

[octoprint]
url = "{octoprint_url}"
api_key = "a-provisioned-key"
fan = "commandable"

[supervisor]
harness = "claude-code"
skill_path = {skill}

[ingress]
shared_secret = "{SECRET}"
answer_bound_ms = 1000

[api]
credential_verifier = "{verifier}"

[safety]
agent_min_interval_s = 0

[safety.allowed]
feedrate = {{ min = 0.5, max = 1.5 }}
flowrate = {{ min = 0.9, max = 1.1 }}
fan = {{ min = 0.0, max = 100.0 }}
chamber_fan = {{ min = 0.0, max = 100.0 }}
bed_target = {{ min = 0.0, max = 110.0 }}
"tool_target:0" = {{ min = 0.0, max = 260.0 }}

[safety.actions]
operator = ["pause", "resume", "cancel", "start_print", "set_feedrate_factor",
            "set_flowrate_factor", "set_tool_target_c", "set_bed_target_c",
            "set_fan_percent", "restore_chamber", "set_chamber_fan", "acknowledge_failure",
            "close_print", "register_spool", "load_spool", "unload_spool", "adjust_spool",
            "retire_spool"]
agent = ["pause", "set_feedrate_factor", "set_fan_percent", "restore_chamber",
         "set_chamber_fan"]
system = ["set_feedrate_factor", "set_flowrate_factor", "set_tool_target_c",
          "set_bed_target_c", "set_fan_percent", "set_chamber_fan"]
"#,
        // A TOML string rather than the path spliced between quotes: a Windows
        // path's separators are escapes inside a basic string.
        state = toml::Value::String(root.join("state").display().to_string()),
        skill = toml::Value::String(committed_skill().display().to_string()),
        verifier = operator_verifier(),
    );
    toml::from_str(&text).expect("the base configuration is a document")
}

/// Set one dotted key of a configuration document.
///
/// # Panics
///
/// Panics when the path names no table, which is a journey naming a field the
/// document does not have.
pub fn set(document: &mut toml::Value, dotted: &str, value: toml::Value) {
    let (table, last) = table_of(document, dotted);
    table.insert(last, value);
}

/// Remove one dotted key of a configuration document.
///
/// # Panics
///
/// Panics when the path names no table.
pub fn remove(document: &mut toml::Value, dotted: &str) {
    let (table, last) = table_of(document, dotted);
    table.remove(&last);
}

/// The table one dotted key lives in, and the key's own last segment.
fn table_of<'a>(document: &'a mut toml::Value, dotted: &str) -> (&'a mut toml::Table, String) {
    let mut segments: Vec<&str> = dotted.split('.').collect();
    let last = segments
        .pop()
        .expect("a key has at least one segment")
        .to_owned();
    let mut here = document;
    for segment in segments {
        here = here
            .get_mut(segment)
            .unwrap_or_else(|| panic!("the document has no `{segment}` table"));
    }
    (
        here.as_table_mut()
            .unwrap_or_else(|| panic!("`{dotted}` does not name a table entry")),
        last,
    )
}

/// Write one configuration document into a root, and answer its path.
#[must_use]
///
/// # Panics
///
/// Panics when the configuration cannot be written under the root.
pub fn write(root: &Path, document: &toml::Value) -> PathBuf {
    let path = root.join(CONFIG_FILE);
    std::fs::write(
        &path,
        toml::to_string(document).expect("a configuration document renders"),
    )
    .expect("the configuration is writable");
    path
}

/// One journey's own world: a running server, and what it was composed from.
pub struct World {
    /// The journey's root, removed when it is dropped.
    pub root: TempDir,
    /// The server, serving.
    pub server: Running,
    /// The machine it is acting on.
    pub printer: Arc<RecordingPrinter>,
    /// The agent it is supervising through.
    pub agent: Arc<StandInAgent>,
    /// Durable state, as the server holds it.
    pub stores: Stores,
    /// The client a journey drives the real surface with, presenting the
    /// operator's credential on every request.
    pub client: reqwest::Client,
    /// That credential: [`OPERATOR`], whose verifier the configuration names.
    pub credential: String,
}

impl World {
    /// A server over a fresh root, with a machine part-way through a print.
    pub async fn open() -> Self {
        Self::open_with(RecordingPrinter::printing(), StandInAgent::new()).await
    }

    /// A server over a fresh root, over the machine and agent given.
    ///
    /// The base configuration names the verifier of [`OPERATOR`], which is
    /// what an operator who issued a credential configures, and every
    /// journey's client presents that credential.
    pub async fn open_with(printer: Arc<RecordingPrinter>, agent: Arc<StandInAgent>) -> Self {
        Self::configured(printer, agent, |_| {}).await
    }

    /// A server over a fresh root, over the machine and agent given, under the
    /// base configuration as one journey edits it.
    pub async fn configured(
        printer: Arc<RecordingPrinter>,
        agent: Arc<StandInAgent>,
        edit: impl FnOnce(&mut toml::Value),
    ) -> Self {
        Self::configured_over(printer, agent, edit, |stores| stores).await
    }

    /// The same, with the durable stores as one journey stands something
    /// between them and the server.
    ///
    /// # Panics
    ///
    /// Panics when the journey's root cannot be made, the configuration is
    /// refused, or the server does not start.
    pub async fn configured_over(
        printer: Arc<RecordingPrinter>,
        agent: Arc<StandInAgent>,
        edit: impl FnOnce(&mut toml::Value),
        between: impl FnOnce(Stores) -> Stores,
    ) -> Self {
        Self::tuned(printer, agent, edit, |_| {}, between).await
    }

    /// The same, the loaded configuration then tuned past what a file may
    /// say — a printer poll faster than the file admits, so a journey waits
    /// seconds rather than minutes on the watch.
    ///
    /// # Panics
    ///
    /// Panics when the journey's root cannot be made, the configuration is
    /// refused, or the server does not start.
    pub async fn tuned(
        printer: Arc<RecordingPrinter>,
        agent: Arc<StandInAgent>,
        edit: impl FnOnce(&mut toml::Value),
        tune: impl FnOnce(&mut ServerConfig),
        between: impl FnOnce(Stores) -> Stores,
    ) -> Self {
        Self::tuned_on(Arc::new(SystemClock), printer, agent, edit, tune, between).await
    }

    /// The same, on the clock one journey reads the server's own waits from.
    ///
    /// # Panics
    ///
    /// Panics when the journey's root cannot be made, the configuration is
    /// refused, or the server does not start.
    pub async fn tuned_on(
        clock: Arc<dyn Clock>,
        printer: Arc<RecordingPrinter>,
        agent: Arc<StandInAgent>,
        edit: impl FnOnce(&mut toml::Value),
        tune: impl FnOnce(&mut ServerConfig),
        between: impl FnOnce(Stores) -> Stores,
    ) -> Self {
        let root = TempDir::new().expect("a journey's own root");
        let mut configured = document(root.path(), "http://127.0.0.1:1");
        edit(&mut configured);
        let path = write(root.path(), &configured);
        let mut config = ServerConfig::load(&path).expect("the base configuration is accepted");
        tune(&mut config);
        let (server, stores) = start(clock, &config, &printer, &agent, between).await;
        let credential = OPERATOR.to_owned();
        Self {
            root,
            server,
            printer,
            agent,
            stores,
            client: presenting(&credential),
            credential,
        }
    }

    /// Stop this server and start another over the same state directory.
    ///
    /// This is what a restart is: the store and the session directory are the
    /// whole of the state, and nothing else is carried across.
    pub async fn restart(self) -> Self {
        self.restart_over(|stores| stores).await
    }

    /// The same, with the durable stores of the new server as one journey
    /// stands something between them and it.
    pub async fn restart_over(self, between: impl FnOnce(Stores) -> Stores) -> Self {
        let Self {
            root,
            server,
            printer,
            agent,
            client,
            credential,
            ..
        } = self;
        let config = server.config().clone();
        server.stop().await;
        let (server, stores) =
            start(Arc::new(SystemClock), &config, &printer, &agent, between).await;
        Self {
            root,
            server,
            printer,
            agent,
            stores,
            client,
            credential,
        }
    }

    /// Stop this server, attempt a start over the same state directory with
    /// something stood between the store and it that the start is refused
    /// over, and then start again with nothing between them — answering why
    /// the attempt was refused.
    ///
    /// # Panics
    ///
    /// Panics when the attempt started, which is a journey whose refusal did
    /// not happen.
    pub async fn restart_refused_over(
        self,
        between: impl FnOnce(Stores) -> Stores,
    ) -> (Self, String) {
        let config = self.server.config().clone();
        let Self {
            root,
            server,
            printer,
            agent,
            client,
            credential,
            ..
        } = self;
        server.stop().await;
        let stores = between(Stores::of(Arc::new(
            SqliteStore::open(&config.state_dir).expect("the store opens on the state directory"),
        )));
        let vision = Arc::new(
            ObicoVision::new(ObicoVisionConfig::default())
                .expect("the adapter is built")
                .with_api(config.obico_api.clone()),
        );
        let refused = Server::start_with(
            config.clone(),
            Ports {
                printer: Arc::clone(&printer) as Arc<dyn printobserver_printer_api::PrinterPort>,
                stores,
                vision,
                agent: Arc::clone(&agent) as Arc<dyn printobserver_supervisor_api::SupervisorPort>,
            },
        )
        .await
        .expect_err("the start was refused");
        let (server, stores) = start(Arc::new(SystemClock), &config, &printer, &agent, |stores| {
            stores
        })
        .await;
        (
            Self {
                root,
                server,
                printer,
                agent,
                stores,
                client,
                credential,
            },
            refused.to_string(),
        )
    }

    /// The state directory this world's store lives in.
    #[must_use]
    pub fn state_dir(&self) -> PathBuf {
        self.server.config().state_dir.clone()
    }

    /// One URL beneath the versioned prefix.
    #[must_use]
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.server.base_url())
    }

    /// One whole path on this server, prefix included.
    #[must_use]
    pub fn at(&self, whole_path: &str) -> String {
        format!("http://{}{whole_path}", self.server.address())
    }

    /// One operation's URL, with the print substituted into it.
    ///
    /// The path an operation declares already carries the versioned prefix, so
    /// this is taken as a whole path rather than beneath one.
    #[must_use]
    ///
    /// A spool command's path names a spool rather than a print, and is given
    /// one nothing holds: a journey about a spool it registered names that one
    /// with [`World::spool_url`].
    pub fn operation_url(&self, path: &str, print_id: PrintId) -> String {
        self.at(&path.replace("{print_id}", &print_id.to_string()).replace(
            "{spool_id}",
            &printobserver_core::SpoolId::new().to_string(),
        ))
    }

    /// One spool operation's URL, about one spool.
    ///
    /// # Panics
    ///
    /// Panics when the server declares no operation of that name.
    #[must_use]
    pub fn spool_url(&self, operation: &str, spool_id: &str) -> String {
        let declared =
            printobserver_server::operation(operation).expect("the operation is declared");
        self.at(&declared.full_path().replace("{spool_id}", spool_id))
    }

    /// Open one print to act on.
    ///
    /// # Panics
    ///
    /// Panics when the store will not open a print.
    pub async fn open_print(&self) -> PrintId {
        self.stores
            .prints
            .open_print(Some(4211), Some("benchy.gcode".to_owned()))
            .await
            .expect("a print opens")
            .id
    }

    /// Read one answer without asking it to be JSON, for a journey about a
    /// path this server serves nothing at.
    ///
    /// # Panics
    ///
    /// Panics when the server does not answer, or answers with a body that
    /// cannot be read.
    pub async fn raw_get(&self, url: &str) -> (reqwest::StatusCode, String, String) {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .expect("the server answers");
        let status = response.status();
        let media = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let text = response.text().await.expect("an answer has a body");
        (status, media, text)
    }

    /// Read one JSON answer, and the status it came under.
    ///
    /// # Panics
    ///
    /// Panics when the server does not answer, or answers with a body that
    /// cannot be read.
    pub async fn get(&self, url: &str) -> (reqwest::StatusCode, serde_json::Value) {
        let response = self
            .client
            .get(url)
            .header(reqwest::header::ACCEPT, printobserver_server::MEDIA_TYPE)
            .send()
            .await
            .expect("the server answers");
        read(response).await
    }

    /// Send one JSON body, and read the JSON answer.
    ///
    /// # Panics
    ///
    /// Panics when the server does not answer, or answers with a body that
    /// cannot be read.
    pub async fn post(
        &self,
        url: &str,
        body: &serde_json::Value,
    ) -> (reqwest::StatusCode, serde_json::Value) {
        let response = self
            .client
            .post(url)
            .json(body)
            .send()
            .await
            .expect("the server answers");
        read(response).await
    }

    /// Replace one record with a JSON body, and read the JSON answer.
    ///
    /// # Panics
    ///
    /// Panics when the server does not answer, or answers with a body that
    /// cannot be read.
    pub async fn put(
        &self,
        url: &str,
        body: &serde_json::Value,
    ) -> (reqwest::StatusCode, serde_json::Value) {
        let response = self
            .client
            .put(url)
            .json(body)
            .send()
            .await
            .expect("the server answers");
        read(response).await
    }
}

/// A client presenting one credential on every request it makes.
///
/// # Panics
///
/// Panics when the credential cannot be a header value, which no credential a
/// server accepts is.
#[must_use]
pub fn presenting(credential: &str) -> reqwest::Client {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::AUTHORIZATION,
        reqwest::header::HeaderValue::from_str(&format!("Bearer {credential}"))
            .expect("a credential is a header value"),
    );
    reqwest::Client::builder()
        .default_headers(headers)
        .build()
        .expect("a client is built")
}

/// The status, the media type and the body of one answer.
async fn read(response: reqwest::Response) -> (reqwest::StatusCode, serde_json::Value) {
    let status = response.status();
    let media = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let text = response.text().await.expect("an answer has a body");
    assert!(
        media.starts_with(printobserver_server::MEDIA_TYPE),
        "the server answered under {media:?} rather than JSON: {text}"
    );
    let value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("the answer is not JSON ({error}): {text}"));
    (status, value)
}

/// Start one server over the ports a journey supplies, with whatever it
/// stands between the durable stores and the server.
async fn start(
    clock: Arc<dyn Clock>,
    config: &ServerConfig,
    printer: &Arc<RecordingPrinter>,
    agent: &Arc<StandInAgent>,
    between: impl FnOnce(Stores) -> Stores,
) -> (Running, Stores) {
    let stores = between(Stores::of(Arc::new(
        SqliteStore::open(&config.state_dir).expect("the store opens on the state directory"),
    )));
    let vision = Arc::new(
        ObicoVision::new(ObicoVisionConfig::default())
            .expect("the adapter is built")
            .with_api(config.obico_api.clone()),
    );
    let server = Box::pin(Server::start_with_clock(
        config.clone(),
        Ports {
            printer: Arc::clone(printer) as Arc<dyn printobserver_printer_api::PrinterPort>,
            stores: stores.clone(),
            vision,
            agent: Arc::clone(agent) as Arc<dyn printobserver_supervisor_api::SupervisorPort>,
        },
        clock,
    ))
    .await
    .expect("the server starts");
    (server, stores)
}

/// A body one spool command takes, carrying a reason, the operator as its
/// actor, and whatever else the command needs: the registration of a spool of
/// PLA, a load onto tool 0, an adjustment to a figure.
///
/// # Panics
///
/// Panics when the body it starts from is not an object, which would be a
/// change to this function rather than to any journey.
#[must_use]
pub fn spool_body(kind: printobserver_core::ActionKind) -> serde_json::Value {
    use printobserver_core::ActionKind;
    let mut body = serde_json::json!({
        "reason": "a journey is asking the ledger",
        "actor": "operator",
    });
    let object = body.as_object_mut().expect("the body is an object");
    match kind {
        ActionKind::RegisterSpool => {
            object.insert("name".to_owned(), serde_json::json!("a journey's spool"));
            object.insert("material".to_owned(), serde_json::json!("PLA"));
            object.insert("initial_g".to_owned(), serde_json::json!(1000.0));
        }
        ActionKind::LoadSpool => {
            object.insert("tool".to_owned(), serde_json::json!(0));
        }
        ActionKind::AdjustSpool => {
            object.insert("remaining_g".to_owned(), serde_json::json!(500.0));
        }
        _ => {}
    }
    body
}

/// One recovery action's body, which its own bounds accept.
#[must_use]
pub fn recovery_body(
    kind: printobserver_server::RecoveryActionKind,
) -> printobserver_types::serde_json::Value {
    use printobserver_server::RecoveryActionKind;
    use printobserver_types::serde_json::json;
    let mut body = match kind {
        RecoveryActionKind::RecoverLift => json!({ "mm": 5.0 }),
        RecoveryActionKind::RecoverCool => json!({}),
        RecoveryActionKind::RecoverFan => json!({ "percent": 50.0 }),
        RecoveryActionKind::RecoverHeat => json!({ "tool": 0, "target_c": 150.0 }),
        RecoveryActionKind::RecoverPark | RecoveryActionKind::RecoverHomeXy => {
            json!({ "clearance_asserted": true })
        }
        RecoveryActionKind::RecoverHomeZ => json!({ "bed_clear_asserted": true }),
    };
    body["actor"] = json!("operator");
    body["reason"] = json!("free the nozzle from the part");
    body
}

/// The body a manifest write takes: the manifest, and why it is being written.
///
/// A manifest narrows what any actor may ask for, so replacing one carries a
/// reason exactly as every other change does.
#[must_use]
pub fn manifest_write(manifest: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "reason": "a journey is writing the bounds this print runs under",
        "manifest": manifest,
    })
}

/// The manifest a journey's start is bounded by: the contract's full sample,
/// every field it declares, but naming no camera check — a start naming one is
/// held to a check this journey's store records, which only the camera-check
/// journeys make.
#[must_use]
pub fn start_manifest() -> printobserver_core::JobManifest {
    printobserver_core::JobManifest {
        camera_check: None,
        ..<printobserver_core::JobManifest as printobserver_types::contract::Sample>::sample_full()
    }
}

/// One `Obico` failure alert, as the producer posts it.
///
/// The committed sample is what the ingress journeys post; this is what a
/// journey that needs a *second* alert about the same print, or an alert naming
/// an image host it controls, builds from it.
///
/// # Panics
///
/// Panics when the committed sample is not JSON.
#[must_use]
pub fn failure_alert(obico_print_id: i64, image_url: &str) -> serde_json::Value {
    let mut sample: serde_json::Value =
        serde_json::from_str(committed_sample()).expect("the committed sample is JSON");
    sample["print"]["id"] = serde_json::json!(obico_print_id);
    sample["img_url"] = serde_json::json!(image_url);
    sample
}

/// The committed `Obico` failure alert sample, read from the adapter's own file.
#[must_use]
pub fn committed_sample() -> &'static str {
    include_str!("../../../printobserver-obico/samples/obico/failure-alert.json")
}

/// Every file under a directory whose bytes carry `needle`, for a journey about
/// what is written nowhere.
#[must_use]
pub fn files_carrying(root: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files_carrying(&path, needle));
        } else if std::fs::read(&path).is_ok_and(|bytes| {
            bytes
                .windows(needle.len())
                .any(|window| window == needle.as_bytes())
        }) {
            found.push(path);
        }
    }
    found
}
