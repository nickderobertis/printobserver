//! A real supervisor, started by the one command that starts one.
//!
//! Nothing here stands in for the program under test or for the server it
//! talks to. The supervisor is `printobserver server` as a subprocess, over the
//! store the installer creates and the printer port the composition root
//! chooses.
//!
//! # Two worlds, one walk
//!
//! [`World::open`] puts a socket on the far side of the printer port; that is
//! the one thing the fast tier does not have for real, and it is what lets it
//! run in every gate. [`World::against_the_scripted_instance`] puts the
//! `OctoPrint` `just octoprint-up` provisioned there instead, and the same walk
//! runs against both. Where the fast world is **told** what to report,
//! the scripted one is **driven** into it — through this same surface, by the
//! actions that get it there.
//!
//! # Everything a command is configured with is written here
//!
//! A command in the walk is pointed at the recording proxy rather than at the
//! server directly, so that what the server received is read at the wire. Both
//! ways of configuring it are set up: a file this world writes, and the
//! variables the environment carries.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use printobserver_core::store::{EventStore as _, ImageStore as _, PrintStore as _};
use printobserver_types::serde_json::{Value, json};
use tempfile::TempDir;

use crate::announced;
use crate::host::{Answer, Host};
use crate::machine::{Machine, Reports};
use crate::proxy::Proxy;

/// The credential every run in the walk is configured with.
///
/// Thirty-two characters of nothing else, so that a search for any four
/// consecutive characters of it says something: a run of four this program
/// would have printed whatever it was configured with is what the control
/// credential below rules out.
pub const CREDENTIAL: &str = "qz7vk3xhw9mrbt2ycf5jdlgnps46auei";

/// A second credential, for the control run.
///
/// The same walk under this one is searched for the **first** credential's own
/// fragments: a fragment that appears there is one this program prints whatever
/// it is configured with, and is not a leak.
pub const OTHER_CREDENTIAL: &str = "hbxq82wntkr5vzc7jm4pldsgfj39aeoy";

/// The shared secret this world's ingress requires.
pub const SECRET: &str = "a-shared-secret-this-tier-configures";

/// The image this world stores, as bytes a digest can be taken of.
const IMAGE_BYTES: &[u8] = b"not a photograph, but the bytes of one";

/// The frame this world's camera answers a look with: other bytes than the
/// stored image's, so a frame is never mistaken for it.
///
/// A recorded frame of a real print, because a frame is judged before it is
/// kept: bytes that are no picture are recorded as the camera degraded.
pub const FRAME_BYTES: &[u8] =
    include_bytes!("../../../printobserver-server/tests/fixtures/recorded-frame.jpg");

/// Where on the camera's host a frame is answered.
pub const FRAME_PATH: &str = "/api/frame.jpeg";

/// How many times this world asks a real machine to be somewhere before it
/// gives up and says where it actually is.
const SETTLING_ROUNDS: usize = 4;

/// How many times it looks after each asking.
const SETTLING_POLLS: usize = 200;

/// How long it waits between looking: short, because every invocation of the
/// walk against a real machine waits on at least one settling, and the walk
/// runs hundreds of them, so the pause is what that wait costs beyond the
/// machine's own time. The rounds' patience is `SETTLING_POLLS` of these,
/// twenty seconds, whatever this is.
const SETTLING_PAUSE: core::time::Duration = core::time::Duration::from_millis(100);

/// Enough hold-print time for one traced command on the slowest hosted runner.
const INVOCATION_MARGIN_SECONDS: i64 = 120;

/// The reason an action taken only to settle the machine gives.
///
/// Distinct from every reason the walk drives, so an assertion about what a
/// command asked for cannot be satisfied by one of these.
const SETTLING_REASON: &str = "this walk is putting the machine where the next command needs it";

/// The manifest a settling start attaches, which narrows nothing.
const SETTLING_MANIFEST: &str = concat!(
    r#"{"file_name":"settling","material":"PLA","nozzle_diameter_mm":0.4,"#,
    r#""slicer_profile":"the profile settling drove","sheet":"smooth-pei","#,
    r#""allowed":{},"metadata":{}}"#
);

/// The file of the print record a close is about: one the machine never runs.
pub const STALE_FILE: &str = "a-print-left-open.gcode";

/// The reason every spool the world registers for itself is registered with.
const REGISTERING_REASON: &str = "a roll on the shelf, registered before it is used";

/// The name the walk's own spool is registered under.
pub const WALK_SPOOL: &str = "PLA black";

/// The empty weight the walk's own spool is registered with, in grams.
pub const SPOOL_TARE_G: f64 = 250.0;

/// The world whose printer port reaches a socket.
pub const STOOD_IN: &str = "stood-in";

/// The world whose printer port reaches the `OctoPrint` `just octoprint-up`
/// provisioned.
pub const SCRIPTED: &str = "scripted";

/// The world whose printer port reaches a socket and whose supervisor runs the
/// stand-in harness that holds every turn it is given ([`HeldTurns`]).
pub const HOLDING_TURNS: &str = "holding-turns";

/// The world whose stood-in machine runs [`TWO_COLOUR_FILE`], a slice planning
/// two colour changes, and serves its bytes; a journey moves the job through it
/// by [`Machine::stands_at`].
pub const PLANNED_CHANGES: &str = "planned-changes";

/// The name the [`PLANNED_CHANGES`] machine runs its slice under.
pub const TWO_COLOUR_FILE: &str = "two-colour.gcode";

/// That slice: the core crate's committed fixture, in `PrusaSlicer` 2.9.6
/// syntax — white, then `#FF0000` at layer 3, then `#0000FF` at layer 5.
pub const TWO_COLOUR: &[u8] =
    include_bytes!("../../../printobserver-core/tests/fixtures/planned-changes/two-colour.gcode");

/// The world whose stood-in machine runs the 2026-11-26 two-colour box's
/// slice, as `OctoPrint` printed it, its two colour changes made comments of
/// the same length so that no planned change interposes a check and every
/// byte offset stays the print's; a journey moves the job through it by
/// [`Machine::stands_at`].
pub const TWO_COLOUR_BOX: &str = "two-colour-box";

/// The name the [`TWO_COLOUR_BOX`] machine runs its slice under.
pub const TWO_COLOUR_BOX_FILE: &str = "two-colour-box.gcode";

/// The world whose stood-in machine runs the healthy PETG jar top's slice,
/// the print the committed camera calibration draws on unshifted; a journey
/// moves the job through it by [`Machine::stands_at`].
pub const JAR_TOP: &str = "jar-top";

/// The name the [`JAR_TOP`] machine runs its slice under.
pub const JAR_TOP_FILE: &str = "jar-top.gcode";

/// The jar top's slice, the core crate's committed fixture.
pub fn jar_top() -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../printobserver-core/tests/fixtures/real-prints/jar-top-petg.gcode"),
    )
    .expect("the jar top's slice is there")
}

/// The box's slice, its colour changes made comments.
fn two_colour_box() -> Vec<u8> {
    include_bytes!("../../../printobserver-core/tests/fixtures/real-prints/two-colour-box.gcode")
        .split(|byte| *byte == b'\n')
        .map(|line| {
            if line == b"M600" {
                b";600".as_slice()
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join(&b'\n')
}

/// What is on the far side of the printer port.
pub enum Printer {
    /// A socket answering the documents a machine answers.
    StoodIn(Machine),
    /// The `OctoPrint` instance `just octoprint-up` provisioned.
    Scripted {
        /// Where it answers.
        url: String,
        /// The key it was provisioned with.
        api_key: String,
        /// The file it has to print, which its bring-up uploaded.
        file: String,
        /// How long one print of that file runs for, in seconds.
        runs_for_s: i64,
    },
}

impl Printer {
    /// Where the server is configured to find it.
    fn url(&self) -> String {
        match self {
            Self::StoodIn(machine) => machine.url(),
            Self::Scripted { url, .. } => url.clone(),
        }
    }

    /// The key the server authenticates to it with.
    fn api_key(&self) -> String {
        match self {
            Self::StoodIn(_) => "a-provisioned-key".to_owned(),
            Self::Scripted { api_key, .. } => api_key.clone(),
        }
    }
}

/// What the walk drives, and everything it was started from.
pub struct World {
    /// This world's own root, removed when it is dropped.
    pub root: TempDir,
    /// The machine on the far side of the printer port.
    pub printer: Printer,
    /// What a command is configured to reach the supervisor through.
    pub proxy: Proxy,
    /// The print every command in the walk is about: the one the machine's
    /// job is, which a read that finds that job over closes and a start, or a
    /// job the machine is put back to running, replaces ([`Self::follows`]).
    print: std::sync::Mutex<String>,
    /// The image the materialization commands are about.
    pub image_id: String,
    /// The event the acknowledgement command is about.
    pub event_id: String,
    /// A print that has ended, which every action the policy is asked about
    /// is refused against for there being no print to act on: made the first
    /// time a journey asks for it, so a world nobody asks it of lists no print
    /// beside its own.
    ended: std::sync::OnceLock<String>,
    /// The spool the walk's spool commands are about: registered the first
    /// time a journey asks for it, with a tare so a scale reading can correct
    /// it, and put on or off tool 0 as each command needs it.
    spool: std::sync::OnceLock<String>,
    /// The spool a retirement is about now: a fresh one before each, because
    /// a spool is retired once.
    retiring: std::sync::Mutex<Option<String>>,
    /// A spool already retired, which every command about one is refused for
    /// by the ledger.
    retired: std::sync::OnceLock<String>,
    /// The print record a close is about now: one printobserver left open for
    /// a file the machine is not running, opened in the store the first time a
    /// close is prepared for and again after one closes it.
    stale: std::sync::Mutex<Option<String>>,
    /// An event of the printer's history written after the walk's spool was
    /// registered, which a history read pages from.
    cursor: std::sync::OnceLock<String>,
    /// The camera a look takes its frame from.
    pub camera: Host,
    /// The skill the supervisor is configured with.
    skill: PathBuf,
    /// The supervisor, running.
    pub(crate) server: Child,
    /// What the supervisor has printed, read as it prints it.
    pub(crate) said: std::sync::Mutex<announced::Stream>,
    /// The harness whose turns hold their print, when this world's supervisor
    /// runs one ([`HOLDING_TURNS`]).
    held: Option<HeldTurns>,
}

/// The directory a world's supervisor finds its harness in, holding the
/// stand-in whose every supervision turn holds its print until it is let go.
///
/// The stand-in is `printobserver-held-turn`, put there under the name of the
/// harness the world configures. While [`HOLD`] is in the directory every turn
/// it runs stays running, having written [`HELD`] and its print's identifier
/// beside itself; once it is gone each returns, refusing the turn.
#[derive(Debug)]
pub struct HeldTurns {
    /// The directory, removed when it is dropped.
    directory: TempDir,
}

/// The harness every world's supervisor is configured with.
const HARNESS: &str = "claude-code";

/// The file whose presence holds every turn the stand-in runs.
const HOLD: &str = "hold";

/// What the file a held turn writes is named, before its print.
const HELD: &str = "held-";

impl HeldTurns {
    /// Put the stand-in in a directory of its own.
    fn new() -> Self {
        let directory = TempDir::new().expect("a directory for the harness");
        let harness = printobserver_server::SIGN_INS
            .iter()
            .find(|entry| entry.identity() == HARNESS)
            .unwrap_or_else(|| panic!("`{HARNESS}` is not in the adapter's table"));
        let program = format!("{}{}", harness.program(), std::env::consts::EXE_SUFFIX);
        std::fs::copy(
            env!("CARGO_BIN_EXE_printobserver-held-turn"),
            directory.path().join(program),
        )
        .expect("the stand-in harness copies into place");
        Self { directory }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl World {
    /// Start one: a machine, a store with a print and an image in it, and the
    /// supervisor over both.
    ///
    /// # Panics
    ///
    /// Panics when the supervisor did not start, which is a world nothing in
    /// the walk could be driven against.
    /// # Panics
    ///
    /// Panics when the scripted environment was asked for and is not up,
    /// naming the recipe that brings one up: a tier that quietly passed against
    /// no printer would prove nothing, so there is no fallback and no skip.
    pub fn open(world: &str) -> Self {
        if world == HOLDING_TURNS {
            let held = HeldTurns::new();
            let mut opened =
                Self::configured_with(STOOD_IN, &committed_skill(), Some(held.directory.path()));
            opened.held = Some(held);
            return opened;
        }
        Self::configured_with(world, &committed_skill(), None)
    }

    /// The same, with the supervisor configured with the skill at `skill` — an
    /// installed one rather than the tree's — and running with `harness` as the
    /// whole of its path, when a journey puts a harness there.
    ///
    /// # Panics
    ///
    /// The same as [`World::open`].
    pub fn configured_with(world: &str, skill: &Path, harness: Option<&Path>) -> Self {
        Self::configured(world, skill, harness, |_| {})
    }

    /// The same, with the supervisor's configuration as one journey edits it.
    ///
    /// # Panics
    ///
    /// The same as [`World::open`].
    pub fn configured(
        world: &str,
        skill: &Path,
        harness: Option<&Path>,
        edit: impl FnOnce(&mut Value),
    ) -> Self {
        Self::over(
            match world {
                STOOD_IN => Printer::StoodIn(Machine::start()),
                PLANNED_CHANGES => {
                    Printer::StoodIn(Machine::running(TWO_COLOUR_FILE, TWO_COLOUR.to_vec()))
                }
                TWO_COLOUR_BOX => {
                    Printer::StoodIn(Machine::running(TWO_COLOUR_BOX_FILE, two_colour_box()))
                }
                JAR_TOP => return Self::jar_top_sliced(jar_top(), skill, harness, edit),
                SCRIPTED => crate::scripted::scripted(),
                other => panic!("there is no `{other}` world to open"),
            },
            skill,
            harness,
            edit,
            None,
        )
    }

    /// The same, with the supervisor started over a copy of `database` — a
    /// store an earlier release wrote — rather than over a store of its own,
    /// so the first thing to open it is the supervisor under test.
    ///
    /// # Panics
    ///
    /// The same as [`World::open`], and when the database cannot be copied.
    pub fn upgraded_from(world: &str, database: &Path) -> Self {
        Self::over(
            match world {
                STOOD_IN => Printer::StoodIn(Machine::start()),
                SCRIPTED => crate::scripted::scripted(),
                other => panic!("there is no `{other}` world to open"),
            },
            &committed_skill(),
            None,
            |_| {},
            Some(database),
        )
    }

    /// The [`JAR_TOP`] world as [`World::configured`] opens it, its machine
    /// running `bytes` under the jar top's file name: the slice as another
    /// slicer, or another setting, wrote it.
    ///
    /// # Panics
    ///
    /// The same as [`World::open`].
    pub fn jar_top_sliced(
        bytes: Vec<u8>,
        skill: &Path,
        harness: Option<&Path>,
        edit: impl FnOnce(&mut Value),
    ) -> Self {
        Self::over(
            Printer::StoodIn(Machine::running(JAR_TOP_FILE, bytes)),
            skill,
            harness,
            edit,
            None,
        )
    }

    /// A world over whatever is on the far side of the printer port.
    fn over(
        printer: Printer,
        skill: &Path,
        harness: Option<&Path>,
        edit: impl FnOnce(&mut Value),
        database: Option<&Path>,
    ) -> Self {
        let root = TempDir::new().expect("this tier's own root");
        let state = root.path().join("state");
        std::fs::create_dir_all(&state).expect("a state directory");
        let file = printable_file(&printer);
        // A store an earlier release wrote is opened first by the supervisor,
        // so the world's own records are put in it only once that has.
        let seeded_first = match database {
            Some(database) => {
                std::fs::copy(
                    database,
                    state.join(printobserver_store_sqlite::DATABASE_FILE_NAME),
                )
                .expect("the earlier release's store copies");
                None
            }
            None => Some(seed(&state, &file)),
        };
        let camera = Host::answering(Answer::image(FRAME_BYTES));

        let configuration = root.path().join("server.toml");
        let mut document = server_value(&state, &printer, skill);
        document["camera"] = json!({ "snapshot_url": camera.url(FRAME_PATH) });
        edit(&mut document);
        std::fs::write(&configuration, toml_of(&document)).expect("the configuration is writable");
        // Nothing on the path the supervisor runs with. No journey here is about
        // a supervision turn, and an alert one of them posts prompts one: over
        // whatever harness this host happens to have installed, that turn would
        // be a real conversation with a real agent. With nothing to find it
        // fails the way a missing harness does, recorded against the event.
        // A journey that is about a turn names the one harness it put there.
        let no_harness = root.path().join("no-harness-on-this-path");
        std::fs::create_dir_all(&no_harness).expect("an empty directory to search");
        let search = harness.map_or_else(
            || no_harness.as_os_str().to_owned(),
            |path| path.as_os_str().to_owned(),
        );
        let (server, address, said) = supervising(&configuration, &search);
        let (print_id, image_id, event_id) = seeded_first.unwrap_or_else(|| seed(&state, &file));
        let proxy = Proxy::in_front_of(address);

        let world = Self {
            root,
            printer,
            proxy,
            print: std::sync::Mutex::new(print_id),
            image_id,
            event_id,
            ended: std::sync::OnceLock::new(),
            spool: std::sync::OnceLock::new(),
            retiring: std::sync::Mutex::new(None),
            retired: std::sync::OnceLock::new(),
            stale: std::sync::Mutex::new(None),
            cursor: std::sync::OnceLock::new(),
            camera,
            skill: skill.to_path_buf(),
            server,
            said: std::sync::Mutex::new(said),
            held: None,
        };
        std::fs::write(world.client_config(), world.client_document(CREDENTIAL))
            .expect("the client configuration is writable");
        std::fs::write(
            world.other_client_config(),
            world.client_document(OTHER_CREDENTIAL),
        )
        .expect("the client configuration is writable");
        world
    }

    /// Everything the supervisor has printed so far, without stopping it.
    pub fn said_so_far(&self) -> String {
        let mut stream = self
            .said
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while let Ok(line) = stream.lines.try_recv() {
            stream.printed.push_str(&line);
        }
        stream.printed.clone()
    }

    /// Tell a stood-in machine to refuse everything it is asked, or to stop.
    ///
    /// Only a socket can be told to have a bad day on demand; a real machine is
    /// asked for what it can do and answers for itself.
    pub fn machine_refuses(&self, refusing: bool) -> bool {
        match &self.printer {
            Printer::StoodIn(machine) => {
                machine.refusing(refusing);
                true
            }
            Printer::Scripted { .. } => false,
        }
    }

    /// Tell a stood-in machine to refuse everything it is asked to do while it
    /// goes on answering reads, or to stop. Answers whether this world has one.
    pub fn machine_refuses_actions(&self, refusing: bool) -> bool {
        match &self.printer {
            Printer::StoodIn(machine) => {
                machine.refusing_actions(refusing);
                true
            }
            Printer::Scripted { .. } => false,
        }
    }

    /// Tell a stood-in machine to drop every request unanswered, as one
    /// switched off does, or to stop.
    ///
    /// Only a socket can be switched off on demand: answers whether this world
    /// has one.
    pub fn machine_is_unreachable(&self, unreachable: bool) -> bool {
        match &self.printer {
            Printer::StoodIn(machine) => {
                machine.unreachable(unreachable);
                true
            }
            Printer::Scripted { .. } => false,
        }
    }

    /// Tell a stood-in machine to report itself part-way through cancelling
    /// its job, or to stop: a state no command leaves a socket in, because it
    /// honours a cancel at once.
    pub fn machine_is_cancelling(&self, cancelling: bool) -> bool {
        match &self.printer {
            Printer::StoodIn(machine) => {
                machine.cancelling(cancelling);
                true
            }
            Printer::Scripted { .. } => false,
        }
    }

    /// Raise a supervision turn on one print and answer once that turn is
    /// running, so its print is held: no read that finds the machine's job
    /// over ends it until [`World::lets_the_turn_go`].
    ///
    /// The turn is raised the way the detector raises one, by a failure alert
    /// about `Obico`'s print `obico_print_id`, which the print carries
    /// ([`World::open_record_an_alert_reaches`]). The supervisor takes the
    /// print's turn before it reads anything for the turn and runs the harness
    /// last, so the stand-in saying it is running is the turn being held.
    ///
    /// # Panics
    ///
    /// Panics when this world runs no stand-in that holds its turns, when the
    /// ingress refuses the alert, or when no turn on the print ever runs.
    pub fn holds_a_turn_on(&self, print_id: &str, obico_print_id: i64) {
        let held = self
            .held
            .as_ref()
            .expect("a world holding turns runs the stand-in that holds them");
        let directory = held.directory.path();
        std::fs::write(directory.join(HOLD), "").expect("the hold is writable");
        let running = directory.join(format!("{HELD}{print_id}"));
        let _ = std::fs::remove_file(&running);
        let answered = self.post_a_failure_alert(obico_print_id);
        assert_eq!(
            answered.split_whitespace().nth(1),
            Some("202"),
            "the ingress did not take the alert raising a turn on {print_id}: {answered}"
        );
        for _ in 0..SETTLING_ROUNDS * SETTLING_POLLS {
            if running.exists() {
                return;
            }
            std::thread::sleep(SETTLING_PAUSE);
        }
        panic!(
            "no turn on {print_id} ever ran: {:?}",
            crate::running::read(self, &["history", "--print-id", print_id, "--limit", "100"])
        );
    }

    /// Let every held turn return, and answer once the one on `print_id` has:
    /// the supervisor writes the turn's refusal down after it has let go of
    /// the print.
    ///
    /// # Panics
    ///
    /// Panics when this world runs no stand-in that holds its turns, or when
    /// the turn's refusal is never written down.
    pub fn lets_the_turn_go(&self, print_id: &str) {
        let held = self
            .held
            .as_ref()
            .expect("a world holding turns runs the stand-in that holds them");
        std::fs::remove_file(held.directory.path().join(HOLD)).expect("the hold is removable");
        for _ in 0..SETTLING_ROUNDS * SETTLING_POLLS {
            let history =
                crate::running::read(self, &["history", "--print-id", print_id, "--limit", "100"]);
            let returned = history["events"].as_array().is_some_and(|events| {
                events.iter().any(|event| {
                    event["kind"] == "port_failure"
                        && event["payload"]["site"] == "supervision_turn"
                })
            });
            if returned {
                return;
            }
            std::thread::sleep(SETTLING_PAUSE);
        }
        panic!("the turn on {print_id} never returned");
    }

    /// Post the committed `Obico` failure alert about one of `Obico`'s prints
    /// to the supervisor's own ingress, and answer the status line it came
    /// under.
    ///
    /// Its image names a port nothing listens on, so fetching it fails at once
    /// and is recorded.
    pub fn post_a_failure_alert(&self, obico_print_id: i64) -> String {
        self.post_a_failure_alert_showing(obico_print_id, "http://127.0.0.1:9/snapshot.jpg")
    }

    /// The same, its image the snapshot at `image_url`.
    pub fn post_a_failure_alert_showing(&self, obico_print_id: i64, image_url: &str) -> String {
        use std::io::{Read as _, Write as _};

        let mut alert: Value = printobserver_types::serde_json::from_str(include_str!(
            "../../../printobserver-obico/samples/obico/failure-alert.json"
        ))
        .expect("the committed sample is JSON");
        alert["print"]["id"] = json!(obico_print_id);
        alert["img_url"] = json!(image_url);
        let body = alert.to_string();
        let address = self.proxy.address;
        let mut stream =
            std::net::TcpStream::connect(address).expect("the supervisor is reachable");
        write!(
            stream,
            "POST {}?{}={SECRET} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            printobserver_server::INGRESS_PATH,
            printobserver_server::TOKEN_PARAM,
            body.len()
        )
        .expect("the alert is written");
        let mut answer = String::new();
        stream
            .read_to_string(&mut answer)
            .expect("the answer is read");
        answer.lines().next().unwrap_or_default().to_owned()
    }

    /// Open, directly in the store, a print record of one file carrying
    /// `Obico`'s identifier for it, watched by an open supervision session of
    /// its own, so an alert about that identifier lands on it; answer its
    /// identifier.
    #[must_use]
    pub fn open_record_an_alert_reaches(&self, file: &str, obico_print_id: i64) -> String {
        self.open_record(Some(obico_print_id), Some(file), None)
    }

    /// Open, directly in the store, a print record of one file — or of none
    /// — that nothing will close but a read finding its job over, watched by a
    /// supervision session of its own, open or already closed for a reason;
    /// answer its identifier.
    #[must_use]
    pub fn open_record_with_a_session(
        &self,
        file: Option<&str>,
        closed_for: Option<&str>,
    ) -> String {
        self.open_record(None, file, closed_for)
    }

    /// Open a print record with a session of its own, carrying a provider's
    /// identifier when given one.
    fn open_record(
        &self,
        obico_print_id: Option<i64>,
        file: Option<&str>,
        closed_for: Option<&str>,
    ) -> String {
        with_the_store(self.root.path().join("state"), |store, runtime| {
            runtime.block_on(async {
                use printobserver_core::store::SessionStore as _;
                let print = store
                    .open_print(obico_print_id, file.map(str::to_owned))
                    .await
                    .expect("a record opens");
                let now = printobserver_types::Timestamp::now();
                let mut fields = json!({
                    "print_id": print.id,
                    "session_name": format!("print-{}", print.id),
                    "harness_identity": "claude-code",
                    "created_at": now,
                    "last_turn_at": now,
                });
                if let Some(reason) = closed_for {
                    fields["closed_at"] = json!(now);
                    fields["close_reason"] = json!(reason);
                }
                let session = printobserver_types::serde_json::from_value(fields)
                    .expect("a session reads from its own fields");
                store
                    .put_session(session)
                    .await
                    .expect("the record's session is stored");
                print.id.to_string()
            })
        })
    }

    /// Tell a stood-in machine to answer success and change nothing, or to
    /// stop, and put the temperatures it reports back when it stops.
    ///
    /// The successful no-op, which is the violation this tier's own effect
    /// assertions are driven over. Only a socket can be told to be one; a real
    /// machine either does what it is asked or says why it will not.
    pub fn machine_is_deaf(&self, deaf: bool) -> bool {
        match &self.printer {
            Printer::StoodIn(machine) => {
                machine.deaf(deaf);
                if !deaf {
                    machine.holds_its_starting_temperatures();
                }
                true
            }
            Printer::Scripted { .. } => false,
        }
    }

    /// Wait until the machine reports one state, without asking it for
    /// anything.
    ///
    /// This is what separates a command that worked from a successful no-op:
    /// nothing here moves the machine, so a state it never reaches is one the
    /// command did not produce. A socket honours what it is asked at once; a
    /// real machine takes its own time, which is what the polling is for.
    ///
    /// # Panics
    ///
    /// Panics when the machine never reports it, saying what it is reporting.
    pub fn settles_at(&self, state: Reports, after: &str) {
        for _ in 0..SETTLING_POLLS {
            if self.reported_state() == Some(state) {
                return;
            }
            std::thread::sleep(SETTLING_PAUSE);
        }
        panic!(
            "`{after}` did not leave the machine reporting {state:?}: it is reporting {:?}",
            self.reported_state()
        );
    }

    /// The file this world's printer can be asked to print.
    pub fn printable_file(&self) -> String {
        printable_file(&self.printer)
    }

    /// An endpoint that is not the configured supervisor, for the variant of
    /// this program that connects to one.
    pub fn elsewhere(&self) -> String {
        self.printer
            .url()
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_owned()
    }

    /// Put the machine into the state one command is valid from.
    ///
    /// A socket is told. A real printer is **driven** there, through this same
    /// surface, by the actions that get it there — which is what a print
    /// actually goes through — and then waited for, because a machine takes its
    /// own time.
    ///
    /// # Panics
    ///
    /// Panics when the machine did not reach that state, which is a walk whose
    /// next command could only be refused for being asked from the wrong one.
    pub fn wants(&self, state: Reports) {
        self.drives(state);
        if matches!(state, Reports::Printing | Reports::Paused) {
            self.follows_the_running_print();
        }
    }

    /// A print that has ended, put in the record the first time this is asked.
    #[must_use]
    pub fn ended_print_id(&self) -> String {
        self.ended
            .get_or_init(|| {
                with_the_store(self.root.path().join("state"), |store, runtime| {
                    runtime.block_on(async {
                        let earlier = store
                            .open_print(Some(4199), Some("an-earlier-print.gcode".to_owned()))
                            .await
                            .expect("an earlier print opens");
                        store
                            .end_print(
                                earlier.id,
                                printobserver_core::records::PrinterState::Operational,
                                printobserver_types::Timestamp::now(),
                                "it finished before this journey asked about it".to_owned(),
                            )
                            .await
                            .expect("the earlier print ends");
                        earlier.id.to_string()
                    })
                })
            })
            .clone()
    }

    /// The print record a close is about now, opening one the first time.
    #[must_use]
    pub fn stale_print_id(&self) -> String {
        self.stale
            .lock()
            .expect("the record a close is about")
            .get_or_insert_with(|| self.left_open())
            .clone()
    }

    /// Open, directly in the store, a print record printobserver left open:
    /// one of a file the machine is not running, so no read of the machine
    /// finds it over while the machine runs its own job.
    fn left_open(&self) -> String {
        with_the_store(self.root.path().join("state"), |store, runtime| {
            runtime.block_on(async {
                store
                    .open_print(None, Some(STALE_FILE.to_owned()))
                    .await
                    .expect("a record left open opens")
                    .id
                    .to_string()
            })
        })
    }

    /// Whether the record a close is about now is still open, read through
    /// this same surface.
    fn stale_is_open(&self, print_id: &str) -> bool {
        let ran = Command::new(env!("CARGO_BIN_EXE_printobserver"))
            .args(["status", "--print-id", print_id, "--json", "--config"])
            .arg(self.client_config())
            .output()
            .expect("a status read runs");
        let read: Value =
            printobserver_types::serde_json::from_slice(&ran.stdout).unwrap_or(Value::Null);
        ran.status.success() && read.pointer("/print/ended_at").is_none()
    }

    /// Whether one identifier is the ended print's, when one has been made.
    #[must_use]
    pub fn is_the_ended_print(&self, print_id: &str) -> bool {
        self.ended.get().is_some_and(|ended| ended == print_id)
    }

    /// The spool every spool command of the walk is about, registered the
    /// first time this is asked.
    #[must_use]
    pub fn spool_id(&self) -> String {
        self.spool
            .get_or_init(|| self.registered(WALK_SPOOL, "PLA", Some(SPOOL_TARE_G)))
            .clone()
    }

    /// The spool a retirement is about now, registering one the first time.
    #[must_use]
    pub fn retiring_spool_id(&self) -> String {
        self.retiring
            .lock()
            .expect("the spool a retirement is about")
            .get_or_insert_with(|| self.registered("a spool to retire", "PLA", None))
            .clone()
    }

    /// A spool already retired, retired the first time this is asked.
    #[must_use]
    pub fn retired_spool_id(&self) -> String {
        self.retired
            .get_or_init(|| {
                let spool = self.registered("a spool already retired", "PLA", None);
                self.ledger(&["retire-spool", "--spool-id", &spool]);
                spool
            })
            .clone()
    }

    /// Register a spool after the walk's own, the first time this is asked,
    /// and answer the event that registered it — the same event every time
    /// after: a cursor a history read pages from.
    #[must_use]
    pub fn register_history_cursor(&self) -> String {
        let _ = self.spool_id();
        self.cursor
            .get_or_init(|| {
                self.ledger(&[
                    "register-spool",
                    "--name",
                    "a spool a history read pages from",
                    "--material",
                    "PLA",
                    "--initial-g",
                    "1000",
                ])
                .pointer("/events/0/id")
                .and_then(Value::as_str)
                .expect("a registration answers the event it wrote")
                .to_owned()
            })
            .clone()
    }

    /// Put the ledger where one command needs it, through this same surface:
    /// the walk's spool on tool 0 for an unload of it, and off every tool for
    /// anything else — so a load of it can be taken and a start is judged on
    /// no spool the walk left loaded — at its full figure before a correction,
    /// and a fresh spool for a retirement. A close is given an open record of
    /// its own to close.
    pub fn prepare_ledger_for(&self, command: &str) {
        // A close ends the record it is about, so the next one is about a
        // record of its own.
        if command == "close-print" {
            let mut stale = self.stale.lock().expect("the record a close is about");
            if !stale
                .as_deref()
                .is_some_and(|held| self.stale_is_open(held))
            {
                *stale = Some(self.left_open());
            }
            return;
        }
        // A spool command names the print it was taken during, so one asked
        // while the supervisor still holds the last print open answers a
        // different record from the same command asked a moment later.
        if command.ends_with("-spool") {
            self.no_print_is_open();
        }
        if command == "retire-spool" {
            let fresh = self.registered("a spool to retire", "PLA", None);
            *self
                .retiring
                .lock()
                .expect("the spool a retirement is about") = Some(fresh);
            return;
        }
        // Nothing has loaded the walk's spool before it is registered.
        if self.spool.get().is_none() && !command.contains("spool") {
            return;
        }
        let spool = self.spool_id();
        let read = self.ledger(&["spool", "--spool-id", &spool]);
        let on_tool = read
            .pointer("/spool/lifecycle/tool")
            .and_then(Value::as_i64);
        match (command == "unload-spool", on_tool) {
            (true, None) => {
                self.ledger(&["load-spool", "--spool-id", &spool, "--tool", "0"]);
            }
            (false, Some(_)) => {
                self.ledger(&["unload-spool", "--spool-id", &spool]);
            }
            _ => {}
        }
        // A correction is from a figure of its own, so every run of one
        // answers the same correction rather than one from the run before.
        if command == "adjust-spool" {
            self.ledger(&[
                "adjust-spool",
                "--spool-id",
                &spool,
                "--remaining-g",
                "1000",
            ]);
        }
    }

    /// Register one spool through this same surface, and answer its identifier.
    fn registered(&self, name: &str, material: &str, tare_g: Option<f64>) -> String {
        let tare = tare_g.map(|tare| tare.to_string());
        let mut asked = vec![
            "register-spool",
            "--name",
            name,
            "--material",
            material,
            "--initial-g",
            "1000",
        ];
        if let Some(tare) = tare.as_deref() {
            asked.extend_from_slice(&["--tare-g", tare]);
        }
        // The one registration a reader of the worked examples meets, so it
        // says what a person registering a roll would.
        self.ledger_saying(&asked, REGISTERING_REASON)
            .pointer("/spool/id")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("the walk could not register `{name}`"))
            .to_owned()
    }

    /// An event of a print's own that others followed, which a context read
    /// can be asked since: the oldest of its recent events, read through the
    /// program.
    #[must_use]
    pub fn an_earlier_event_of(&self, print_id: &str) -> String {
        let read = self.ledger(&["context", "--print-id", print_id]);
        read.pointer("/context/recent_events")
            .and_then(Value::as_array)
            .and_then(|events| events.last())
            .and_then(|event| event["id"].as_str())
            .unwrap_or_else(|| panic!("{print_id} has no event to be read since: {read}"))
            .to_owned()
    }

    /// Ask the ledger for one thing, for no reason but setting the walk up,
    /// and answer what it said.
    fn ledger(&self, asked: &[&str]) -> Value {
        self.ledger_saying(asked, SETTLING_REASON)
    }

    /// The same, giving a reason of its own.
    fn ledger_saying(&self, asked: &[&str], reason: &str) -> Value {
        let mut given = asked.to_vec();
        if given.first().is_some_and(|command| {
            printobserver::surface::command(command)
                .and_then(|found| found.operation)
                .is_some_and(|operation| operation.is_mutating())
        }) {
            given.extend_from_slice(&["--actor", "operator", "--reason", reason]);
        }
        let ran = Command::new(env!("CARGO_BIN_EXE_printobserver"))
            .args(&given)
            .args(["--json", "--config"])
            .arg(self.client_config())
            .output()
            .expect("a ledger command runs");
        assert!(
            ran.status.success(),
            "the walk could not set the ledger up with {given:?}: {}",
            String::from_utf8_lossy(&ran.stderr)
        );
        printobserver_types::serde_json::from_slice(&ran.stdout).unwrap_or(Value::Null)
    }

    /// The print every command in the walk is about now.
    #[must_use]
    pub fn print_id(&self) -> String {
        self.print
            .lock()
            .expect("the print the walk is about")
            .clone()
    }

    /// Be about this print from now on: the one a start answered, or the one
    /// the machine's job is.
    pub fn follows(&self, print_id: &str) {
        print_id.clone_into(&mut self.print.lock().expect("the print the walk is about"));
    }

    /// Follow the print the listing names active, when it names one.
    ///
    /// A print ends when a read finds its job over, so once the walk has had
    /// the machine cancel or sit idle, the job it is put back to running is a
    /// print of its own: the listing is where that print is found.
    fn follows_the_running_print(&self) {
        let read = Command::new(env!("CARGO_BIN_EXE_printobserver"))
            .args(["prints", "--json", "--config"])
            .arg(self.client_config())
            .output()
            .expect("a listing runs");
        let listing: Value =
            printobserver_types::serde_json::from_slice(&read.stdout).unwrap_or(Value::Null);
        if let Some(active) = listing.get("active").and_then(Value::as_str) {
            self.follows(active);
        }
    }

    /// Wait until the supervisor holds no print open, reading the listing that
    /// closes every print the machine shows is over.
    ///
    /// The machine reporting idle is not the supervisor having seen it: a
    /// print closes on the next read of the machine, and not while a
    /// supervision turn still holds it, which on a slow host outlasts a
    /// command or two.
    ///
    /// # Panics
    ///
    /// Panics when the listing is refused or is not a list of prints, and
    /// when a print is still open after every look, naming it.
    pub fn no_print_is_open(&self) {
        let mut open = Vec::new();
        for _ in 0..SETTLING_ROUNDS * SETTLING_POLLS {
            let read = Command::new(env!("CARGO_BIN_EXE_printobserver"))
                .args(["prints", "--json", "--config"])
                .arg(self.client_config())
                .output()
                .expect("a listing runs");
            assert!(
                read.status.success(),
                "the walk could not list the prints: {}",
                String::from_utf8_lossy(&read.stderr)
            );
            let listing: Value = printobserver_types::serde_json::from_slice(&read.stdout)
                .unwrap_or_else(|error| panic!("the listing is not a document ({error})"));
            let prints = listing
                .get("prints")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("the listing carries no list of prints: {listing}"));
            // A record with no identifier is still an open print, so it is
            // named by the whole record rather than left out.
            open = prints
                .iter()
                .filter(|print| match print.get("ended_at") {
                    None | Some(Value::Null) => true,
                    Some(Value::String(_)) => false,
                    Some(other) => panic!("a print ended at {other}, which is no instant: {print}"),
                })
                .map(|print| {
                    print
                        .get("id")
                        .and_then(Value::as_str)
                        .map_or_else(|| print.to_string(), str::to_owned)
                })
                .collect();
            if open.is_empty() {
                return;
            }
            std::thread::sleep(SETTLING_PAUSE);
        }
        panic!("the supervisor still holds {open:?} open with the machine idle");
    }

    /// Put the machine in one state, through whatever drives it.
    fn drives(&self, state: Reports) {
        match &self.printer {
            Printer::StoodIn(machine) => machine.reports(state),
            Printer::Scripted { runs_for_s, .. } => {
                // A slow architecture can reach the end of the hold print
                // between observing `printing` and starting the next traced
                // command. Restart it through this program's own surface while
                // there is less than one generous invocation left — measured
                // from how long the print has run against how long the file
                // runs for, because the machine's own estimate of what is left
                // is read off the file's bytes, most of which are its comment
                // header, and says the print is nearly over the moment it
                // starts. A walk that believed it restarted the print before
                // every command, at ten seconds a time.
                if matches!(state, Reports::Printing | Reports::Paused)
                    && self
                        .status()
                        .pointer("/job/print_time_s")
                        .and_then(Value::as_i64)
                        .is_some_and(|elapsed| elapsed > runs_for_s - INVOCATION_MARGIN_SECONDS)
                {
                    self.drive_to(Reports::Operational);
                }
                self.drive_to(state);
            }
        }
    }

    /// The configuration file a command is given when it is given one.
    pub fn client_config(&self) -> PathBuf {
        self.root.path().join("client.toml")
    }

    /// The same, under the control credential.
    pub fn other_client_config(&self) -> PathBuf {
        self.root.path().join("other-client.toml")
    }

    /// A configuration file naming the supervisor and no credential.
    pub fn credentialless_config(&self) -> PathBuf {
        let path = self.root.path().join("credentialless.toml");
        std::fs::write(
            &path,
            format!("[client]\nserver = \"{}\"\n", self.proxy.url()),
        )
        .expect("the configuration is writable");
        path
    }

    /// The configuration a supervisor of a fresh install is started under, and
    /// its state directory.
    ///
    /// Its own state directory, named for the journey asking, and no `[api]`
    /// table — what a fresh install carries before its operator puts in the
    /// verifier `credential issue` printed — listening where it is told.
    pub fn unverified_server_config(&self, name: &str, listen: &str) -> (PathBuf, PathBuf) {
        let state = self.root.path().join(format!("{name}-state"));
        std::fs::create_dir_all(&state).expect("a state directory");
        let mut document = server_value(&state, &self.printer, &self.skill);
        let table = document
            .as_object_mut()
            .expect("the configuration is a table");
        table.remove("api");
        table.insert("listen".to_owned(), json!(listen));
        let path = self.root.path().join(format!("{name}-server.toml"));
        std::fs::write(&path, toml_of(&document)).expect("the configuration is writable");
        (path, state)
    }

    /// A configuration file naming no supervisor at all.
    pub fn serverless_config(&self) -> PathBuf {
        let path = self.root.path().join("serverless.toml");
        std::fs::write(&path, "[client]\n").expect("the configuration is writable");
        path
    }

    /// The configuration a second supervisor is started under.
    ///
    /// Its own state directory, because two supervisors over one store is a
    /// second thing this journey would be about.
    pub fn second_server_config(&self) -> PathBuf {
        let state = self.root.path().join("second-state");
        std::fs::create_dir_all(&state).expect("a state directory");
        let path = self.root.path().join("second-server.toml");
        std::fs::write(&path, server_document(&state, &self.printer, &self.skill))
            .expect("the configuration is writable");
        path
    }

    /// A configuration file this program refuses to read.
    pub fn refused_config(&self) -> PathBuf {
        let path = self.root.path().join("refused.toml");
        std::fs::write(&path, "[client]\nthis is not a document\n")
            .expect("the configuration is writable");
        path
    }

    /// The variables that configure a command when no file is named.
    pub fn environment(&self, credential: &str) -> Vec<(String, String)> {
        vec![
            ("PRINTOBSERVER_SERVER".to_owned(), self.proxy.url()),
            ("PRINTOBSERVER_CREDENTIAL".to_owned(), credential.to_owned()),
        ]
    }

    /// Where the image this world stored actually is.
    pub fn image_path(&self) -> PathBuf {
        let relative = self.image_relative_path();
        self.root.path().join("state").join(relative)
    }

    /// Store the image against a fresh alert, so it is one of the print's most
    /// recent events again.
    ///
    /// A context read carries the latest image the print's own recent events
    /// carry, and this walk writes hundreds of events; an alert from before all
    /// of them has fallen out of that window by the time a later journey looks.
    /// What a real print does between two failures is have another one, which
    /// is what this is. The bytes are the same, and the store addresses an
    /// image by its content, so the path does not move.
    pub fn freshen_the_image(&self) {
        self.restore_the_image();
        with_the_store(self.root.path().join("state"), |store, runtime| {
            runtime.block_on(async {
                let print = self.print_id().parse().expect("a print identifier");
                let event = store
                    .append_event(printobserver_core::store::EventDraft {
                        print_id: Some(print),
                        source: printobserver_types::EventSource::new("obico"),
                        received_at: printobserver_types::Timestamp::now(),
                        body: failure_alert_body(),
                        raw: None,
                    })
                    .await
                    .expect("an event is appended");
                store
                    .put_image(
                        print,
                        event.id,
                        Some("http://a-detector.invalid/snapshot.jpg".to_owned()),
                        "image/jpeg".to_owned(),
                        printobserver_types::RawBytes::new(IMAGE_BYTES.to_vec()),
                    )
                    .await
                    .expect("an image is stored");
            });
        });
    }

    /// Put the image's bytes back where the record says they are.
    pub fn restore_the_image(&self) {
        let path = self.image_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("the image's own directory");
        }
        std::fs::write(path, IMAGE_BYTES).expect("the image is writable");
    }

    /// The digest the image record declares.
    pub fn image_digest() -> String {
        use sha2::{Digest as _, Sha256};
        format!("{:x}", Sha256::digest(IMAGE_BYTES))
    }

    /// The digest of the frame this world's camera answers.
    pub fn frame_digest() -> String {
        use sha2::{Digest as _, Sha256};
        format!("{:x}", Sha256::digest(FRAME_BYTES))
    }

    /// Where a look stores the frame this world's camera answers: the store
    /// addresses an image by its content, so every look's frame is this file.
    pub fn frame_path(&self) -> PathBuf {
        let digest = Self::frame_digest();
        self.root
            .path()
            .join("state")
            .join("images")
            .join(&digest[..2])
            .join(digest)
    }

    /// Put the frame's bytes back where every look's record says they are.
    pub fn restore_the_frame(&self) {
        let path = self.frame_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("the frame's own directory");
        }
        std::fs::write(path, FRAME_BYTES).expect("the frame is writable");
    }

    /// Where the image lives beneath the state directory.
    fn image_relative_path(&self) -> String {
        with_the_store(self.root.path().join("state"), |store, runtime| {
            let lookup = runtime
                .block_on(store.image(self.image_id.parse().expect("an image identifier")))
                .expect("the image is there");
            match lookup {
                printobserver_core::store::ImageLookup::Found { record, .. }
                | printobserver_core::store::ImageLookup::FileMissing { record } => {
                    record.relative_path
                }
            }
        })
    }

    /// Drive a real machine into one state, and wait until it reports it.
    ///
    /// Everything here goes through this program's own commands: reading what
    /// the machine is doing is a status read, and moving it is one of the
    /// vocabulary's own actions. So a walk that could not settle the machine is
    /// one whose own surface could not, rather than one whose test harness
    /// could not.
    fn drive_to(&self, state: Reports) {
        let mut said = String::new();
        for _ in 0..SETTLING_ROUNDS {
            if self.reported_state() == Some(state) {
                return;
            }
            said = self.one_step_towards(state);
            for _ in 0..SETTLING_POLLS {
                std::thread::sleep(SETTLING_PAUSE);
                if self.reported_state() == Some(state) {
                    return;
                }
            }
        }
        if matches!(self.printer, Printer::Scripted { .. }) {
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
            match Command::new("uv")
                .current_dir(root)
                .args([
                    "run",
                    "-q",
                    "python",
                    "tools/octoprint-env/octoprint_env.py",
                    "diagnostics",
                    "--supervisor-status",
                    &self.status().to_string(),
                ])
                .env("PRINTOBSERVER_CREDENTIAL", CREDENTIAL)
                .output()
            {
                Ok(ran) => eprintln!(
                    "Printer state deadline diagnostics: {}",
                    String::from_utf8_lossy(&ran.stdout)
                ),
                Err(error) => eprintln!("Printer diagnostics could not run: {error}"),
            }
        }
        panic!(
            "the machine never reported {state:?}: it is reporting {:?}, and the last thing \
             asked of it said {said}",
            self.reported_state()
        );
    }

    /// Ask for the one action that takes the machine towards a state.
    ///
    /// Asked for **once** per round rather than on every poll: a machine takes
    /// its own time to pause, and a walk that asked again every half second
    /// would be asking a machine part-way through pausing to pause.
    fn one_step_towards(&self, state: Reports) -> String {
        // The hold print names no material, and the walk's own spool can be
        // on tool 0 while the machine settles: settling only gets the machine
        // printing, so it goes past the material and sheet checks as an
        // operator at the machine would, and proves neither.
        let starting = &[
            "--file-name",
            &self.printable_file(),
            "--manifest",
            SETTLING_MANIFEST,
            "--override-material-check",
            "true",
            "--override-sheet-check",
            "true",
        ];
        match (state, self.reported_state()) {
            (Reports::Printing, Some(Reports::Paused)) => self.settle("resume", &[]),
            (Reports::Paused, Some(Reports::Printing)) => self.settle("pause", &[]),
            (Reports::Operational, _) => self.settle("cancel", &[]),
            // Anywhere else, what gets the machine printing is starting a
            // print — and a pause is only valid from printing, so that is the
            // step before pausing too.
            (Reports::Printing | Reports::Paused, _) => self.settle("start-print", starting),
            (Reports::Unnamed, _) => {
                panic!("no command puts a real machine in a state its vocabulary does not name")
            }
        }
    }

    /// Put the machine on one temperature, and wait until it reports it.
    ///
    /// Asked for through this same surface and **without a duration**, so it
    /// moves what the machine is holding and opens no bounded intervention.
    /// That is what lets a journey start an adjustment from a value the
    /// adjustment is not about: a command that asked for nothing and a machine
    /// that did nothing would leave the old value there, and the value the
    /// caller asked for would never appear.
    ///
    /// # Panics
    ///
    /// Panics when the machine never reports it, saying what it is reporting.
    pub fn machine_holds(&self, command: &str, also: &[&str], at: &str, degrees: f64) {
        let asked = degrees.to_string();
        let mut given: Vec<&str> = also.to_vec();
        given.extend_from_slice(&["--target-c", &asked]);
        let said = self.settle(command, &given);
        for _ in 0..SETTLING_POLLS {
            if self.reported_target(at) == Some(degrees) {
                return;
            }
            std::thread::sleep(SETTLING_PAUSE);
        }
        panic!(
            "the machine never reported {degrees} at `{at}`: it is reporting {:?}, and the \
             last thing asked of it said {said}",
            self.reported_target(at)
        );
    }

    /// The temperature the machine reports at one place in a status read.
    pub fn reported_target(&self, at: &str) -> Option<f64> {
        self.status().pointer(at).and_then(Value::as_f64)
    }

    /// One status read of this world's print, as the document it answers.
    fn status(&self) -> Value {
        let read = Command::new(env!("CARGO_BIN_EXE_printobserver"))
            .args([
                "status",
                "--print-id",
                &self.print_id(),
                "--json",
                "--config",
            ])
            .arg(self.client_config())
            .output()
            .expect("a status read runs");
        printobserver_types::serde_json::from_slice(&read.stdout).unwrap_or(Value::Null)
    }

    /// What the machine reports it is doing, read through this same surface:
    /// a state the printer vocabulary does not name is [`Reports::Unnamed`].
    pub fn reported_state(&self) -> Option<Reports> {
        let connection = self
            .status()
            .pointer("/printer/connection")
            .cloned()
            .unwrap_or_default();
        match connection.as_str() {
            Some("printing") => Some(Reports::Printing),
            Some("paused") => Some(Reports::Paused),
            Some("operational") => Some(Reports::Operational),
            _ if connection.get("unknown").is_some() => Some(Reports::Unnamed),
            _ => None,
        }
    }

    /// Ask for one action, for no reason but settling the machine.
    ///
    /// What it said is answered rather than dropped, so a walk that could not
    /// settle the machine says why the last attempt did not take.
    fn settle(&self, command: &str, also: &[&str]) -> String {
        let print_id = self.print_id();
        let mut asked = vec![
            command,
            "--print-id",
            &print_id,
            "--actor",
            "operator",
            "--reason",
            SETTLING_REASON,
        ];
        asked.extend_from_slice(also);
        let ran = Command::new(env!("CARGO_BIN_EXE_printobserver"))
            .args(&asked)
            .arg("--config")
            .arg(self.client_config())
            .output()
            .expect("an action runs");
        format!(
            "`{command}` exited {:?}: {}",
            ran.status.code(),
            String::from_utf8_lossy(&ran.stderr)
        )
    }

    /// The client configuration document, under one credential.
    fn client_document(&self, credential: &str) -> String {
        format!(
            "[client]\nserver = \"{}\"\ncredential = \"{credential}\"\n",
            self.proxy.url()
        )
    }
}

/// The body of one failure alert, as the vision adapter writes one down.
///
/// Spelled as the pair the log holds rather than through the adapter's own
/// payload type: this program is a client of the log and may not name the
/// adapter, and what the journeys read back through it is the record.
fn failure_alert_body() -> printobserver_types::EventBody {
    printobserver_types::EventBody {
        kind: printobserver_types::EventKind::new("obico_failure_alert").expect("a kind name"),
        payload: printobserver_types::serde_json::json!({
            "is_warning": true,
            "print_paused": false,
            "obico_print_id": 4211,
            "file_name": "benchy.gcode",
            "started_at": "2026-03-01T12:00:00Z",
            "ended_at": "2026-03-01T12:30:00Z",
        }),
    }
}

/// Do one thing with the store the running supervisor also holds.
///
/// A second connection rather than a second store: the schema is written under
/// a write-ahead log with a lock timeout, which is what lets a journey put
/// something in the record beside a supervisor that is serving from it.
fn with_the_store<T>(
    state: PathBuf,
    doing: impl FnOnce(&printobserver_store_sqlite::SqliteStore, &tokio::runtime::Runtime) -> T,
) -> T {
    let store = printobserver_store_sqlite::SqliteStore::open(state).expect("the store opens");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    doing(&store, &runtime)
}

/// The file one printer can be asked to print.
fn printable_file(printer: &Printer) -> String {
    match printer {
        Printer::StoodIn(machine) => machine.running_file(),
        Printer::Scripted { file, .. } => file.clone(),
    }
}

/// Open a print, append an event and store an image against it.
fn seed(state: &Path, file: &str) -> (String, String, String) {
    let store = printobserver_store_sqlite::SqliteStore::open(state).expect("the store opens");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    runtime.block_on(async {
        let print = store
            .open_print(Some(4211), Some(file.to_owned()))
            .await
            .expect("a print opens");
        let event = store
            .append_event(printobserver_core::store::EventDraft {
                print_id: Some(print.id),
                source: printobserver_types::EventSource::new("obico"),
                received_at: printobserver_types::Timestamp::now(),
                body: failure_alert_body(),
                raw: None,
            })
            .await
            .expect("an event is appended");
        let image = store
            .put_image(
                print.id,
                event.id,
                Some("http://a-detector.invalid/snapshot.jpg".to_owned()),
                "image/jpeg".to_owned(),
                printobserver_types::RawBytes::new(IMAGE_BYTES.to_vec()),
            )
            .await
            .expect("an image is stored");
        (
            print.id.to_string(),
            image.id.to_string(),
            event.id.to_string(),
        )
    })
}

/// The committed skill, `skills/printobserver/SKILL.md`: what `gh skill
/// install` installs on a host, read here from the tree.
pub fn committed_skill() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("skills")
        .join("printobserver")
        .join("SKILL.md")
}

/// How often a world's supervisor has its printer watch read the machine: the
/// most `supervisor.printer_poll_s` admits.
///
/// A watch read that finds the machine idle closes every open record, so one
/// landing between a journey telling the machine to be idle and that journey's
/// own close ends the record behind it. The watch sleeps a whole poll before
/// its first read, and every journey here acts on its world well inside five
/// minutes of opening it; one driving the watch itself configures its own.
pub const WATCH_POLL_S: u64 = printobserver_server::config::PRINTER_POLL_RANGE_S.1;

/// The configuration a second supervisor is started under.
fn server_document(state: &Path, printer: &Printer, skill: &Path) -> String {
    toml_of(&server_value(state, printer, skill))
}

/// The same configuration, as the values it is written from.
pub fn server_value(state: &Path, printer: &Printer, skill: &Path) -> Value {
    json!({
        "state_dir": state.display().to_string(),
        "listen": "127.0.0.1:0",
        "octoprint": {
            "url": printer.url(),
            "api_key": printer.api_key(),
            "fan": "commandable",
        },
        "supervisor": {
            "harness": HARNESS,
            "skill_path": skill.display().to_string(),
            "printer_poll_s": WATCH_POLL_S,
        },
        "ingress": { "shared_secret": SECRET, "answer_bound_ms": 1000 },
        // The machine's own facts every recovery is checked against.
        "recovery": {
            "away_from_bed": "z_plus",
            "max_z_mm": 200.0,
            "max_lift_mm": 50.0,
            "clearance_margin_mm": 5.0,
            "park_xy": [10.0, 200.0],
            "z_home_xy": [100.0, 100.0],
            "z_home_sweeps_bed": false,
        },
        // The credential the walk's own commands are configured with is the
        // operator's, chosen here so that a search for it in anything this
        // program prints finds only a rendering of it, and the supervisor is
        // configured with its verifier alone, as an operator who issued one
        // configures it. The control credential is therefore one it refuses.
        "api": {
            "credential_verifier": printobserver_server::CredentialVerifier::of(CREDENTIAL)
                .to_string(),
        },
        "safety": {
            "agent_min_interval_s": 0,
            "allowed": {
                "feedrate": { "min": 0.5, "max": 1.5 },
                "flowrate": { "min": 0.9, "max": 1.1 },
                "fan": { "min": 0.0, "max": 100.0 },
                "chamber_fan": { "min": 0.0, "max": 100.0 },
                "bed_target": { "min": 0.0, "max": 110.0 },
                "tool_target:0": { "min": 0.0, "max": 260.0 },
            },
            // The operator may ask for everything and the agent for nothing.
            // The walk's commands are the operator's, so its policy rejections
            // are of a value out of bounds and of a print that has ended.
            "actions": {
                "operator": [
                    "pause", "resume", "cancel", "start_print", "set_feedrate_factor",
                    "set_flowrate_factor", "set_tool_target_c", "set_bed_target_c",
                    "set_fan_percent", "restore_chamber", "set_chamber_fan",
                    "acknowledge_failure", "close_print", "register_spool", "load_spool",
                    "unload_spool", "adjust_spool", "retire_spool",
                ],
                "agent": [],
                // The supervisor puts a prior value back through the same
                // policy every other action passes, so a class granted nothing
                // is one whose bounded changes could never be restored.
                "system": [
                    "set_feedrate_factor", "set_flowrate_factor", "set_tool_target_c",
                    "set_bed_target_c", "set_fan_percent", "set_chamber_fan",
                ],
            },
        },
    })
}

/// Start the supervisor over the configuration at `configuration`, with
/// `search` as the whole of its path, and answer it once it has said where it
/// serves.
pub fn supervising(
    configuration: &Path,
    search: &std::ffi::OsStr,
) -> (Child, std::net::SocketAddr, announced::Stream) {
    let mut server = Command::new(env!("CARGO_BIN_EXE_printobserver"))
        .arg("server")
        .arg("--config")
        .arg(configuration)
        .env("PATH", search)
        .stderr(Stdio::piped())
        .spawn()
        .expect("the command that runs the supervisor runs");
    let (address, said) = announced::serving(&mut server, "the command that runs the supervisor");
    (server, address, said)
}

/// One JSON document, as the TOML the supervisor reads it in.
pub fn toml_of(document: &Value) -> String {
    toml::to_string(document).expect("a configuration document renders")
}
