//! A scripted `OctoPrint`, for the journeys a real one cannot be driven into.
//!
//! Compiled only under this crate's `standin` feature, which nothing but a
//! test enables. It is a real HTTP server on a real loopback socket, serving
//! the reads this adapter makes — the job, the printer, the connection — and
//! the push socket, so that a journey drives the real adapter, and everything
//! above it, through a reset landing idle, an error landing offline, or a
//! push socket that drops: the stops `OctoPrint`'s own virtual printer cannot
//! produce on demand. What it answers is the shape the
//! `spike-printer-observability` measurements tabulate for each of them.
//!
//! It lives here because this is the one crate that may spell an `OctoPrint`
//! path; a journey elsewhere scripts it through its methods alone.

use std::io::{Read as _, Write as _};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use printobserver_types::FileName;
use serde_json::{Value, json};

use crate::push::{SOCKET_ACCEPT, SOCKET_KEY};

/// A value no other run shares: `label`, then 32 hexadecimal digits drawn
/// from the standard library's per-process random hasher seed, so that no
/// key or session this stand-in admits is written into the tree.
#[must_use]
pub fn minted(label: &str) -> String {
    use core::hash::BuildHasher as _;
    use std::hash::RandomState;
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let seeds = (std::process::id(), nanos, label);
    let high = RandomState::new().hash_one(seeds);
    let low = RandomState::new().hash_one(seeds);
    format!("{label}-{high:016x}{low:016x}")
}

/// What `GET /api/printer` answers a printer that is not operational with.
const NOT_OPERATIONAL: &str = r#"{"error":"Printer is not operational"}"#;

/// The job one script holds.
#[derive(Debug, Clone, PartialEq)]
pub struct JobScript {
    /// `OctoPrint`'s own word for the job's state.
    pub state: String,
    /// The error it reports.
    pub error: Option<String>,
    /// The file selected, and its size in bytes.
    pub file: Option<(String, i64)>,
    /// How far through the print is, as a percentage.
    pub completion: Option<f64>,
    /// How far into the file the printer has read, in bytes.
    pub filepos: Option<i64>,
    /// How long it has been printing, in seconds.
    pub print_time_s: Option<i64>,
}

impl JobScript {
    /// An idle printer, holding no file.
    #[must_use]
    pub fn idle() -> Self {
        Self {
            state: "Operational".to_owned(),
            error: None,
            file: None,
            completion: None,
            filepos: None,
            print_time_s: None,
        }
    }

    /// A job printing one file, this far in.
    #[must_use]
    pub fn printing(file: &str, size: i64, filepos: i64, print_time_s: i64) -> Self {
        let exact = |bytes: i64| f64::from(u32::try_from(bytes).unwrap_or(u32::MAX));
        let completion = 100.0 * exact(filepos) / exact(size);
        Self {
            state: "Printing".to_owned(),
            error: None,
            file: Some((file.to_owned(), size)),
            completion: Some(completion),
            filepos: Some(filepos),
            print_time_s: Some(print_time_s),
        }
    }
}

/// How the push socket's upgrade is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Upgrade {
    /// Upgraded, as `OctoPrint` upgrades it.
    Accepted,
    /// Refused with a 503.
    Refused,
    /// Upgraded with an accept that matches no key.
    WrongAccept,
    /// Upgraded leaving out its `Upgrade` and `Connection` headers.
    Bare,
    /// Answered with a head that never ends.
    Endless,
}

/// On which side of a request a [`ScriptedOctoPrint::reports_at_next_command`]
/// change lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Landing {
    /// Before the request is answered, so the request itself meets it.
    Before,
    /// Once the request is answered and before its reply is written, so the
    /// request does not meet it and its client's next request does.
    After,
}

/// The print head's endpoint, where a feedrate is sent.
const PRINTHEAD_PATH: &str = "/api/printer/printhead";

/// The tool endpoint, where a target and a flowrate are sent.
const TOOL_PATH: &str = "/api/printer/tool";

/// The command endpoint's request, as its method and its path.
const COMMAND_REQUEST: &str = "POST /api/printer/command";

/// What [`ScriptedOctoPrint::reports`] would report, held until the next
/// request to the command endpoint.
#[derive(Debug)]
struct Pending {
    /// Which side of that request it lands on.
    landing: Landing,
    /// Free text rather than a closed set, as [`Script`]'s own: a journey
    /// scripts `OctoPrint`'s own words, "Offline after error" among them,
    /// which this stand-in reads by prefix.
    connection: String,
    /// Replaces [`Script`]'s whole job, file and progress included.
    job: JobScript,
}

/// What the stand-in holds.
#[derive(Debug)]
struct Script {
    /// The connection's state, in `OctoPrint`'s own word.
    connection: String,
    /// The job.
    job: JobScript,
    /// Each tool's target, tool 0 first: as many tools as the printer reports.
    tool_targets: Vec<f64>,
    /// The bed's target.
    bed_target: f64,
    /// Where the head is.
    position: [f64; 3],
    /// Whether an `M114` is answered on the push socket.
    answers_position: bool,
    /// Which endpoints fail every request they are sent.
    failing: Failing,
    /// The status the bed endpoint refuses every target with, when it does.
    bed_refusal: Option<u16>,
    /// How the push socket's upgrade is answered.
    upgrade: Upgrade,
    /// Every line sent through the command endpoint, with whether a job was
    /// printing when it arrived.
    commands: Vec<(String, bool)>,
    /// Every job command received.
    job_commands: Vec<String>,
    /// Every job request received, as its body.
    job_requests: Vec<Value>,
    /// What every tool's heater reads now, in degrees Celsius.
    tool_actual_c: f64,
    /// Every print-head request received, as its body.
    printhead: Vec<Value>,
    /// Every tool 0 target and every feedrate received, in the order received.
    heat_and_speed: Vec<HeatOrSpeed>,
    /// Every request received, as its method and path.
    requests: Vec<String>,
    /// The key it admits.
    api_key: String,
    /// The session a successful passive login hands out.
    session: String,
    /// The status the passive login is answered with.
    login_status: u16,
    /// The body a successful passive login is answered with, in place of a
    /// session.
    login_body: Option<String>,

    /// The reply an `M114` is answered with in place of the head's position.
    position_reply: Option<String>,
    /// The opcode of every frame the client sent on a push socket.
    client_opcodes: Vec<u8>,
    /// The file whose last print the instance records as a success, its size
    /// and when that print ended, in seconds since the epoch.
    succeeded: Option<(String, i64, f64)>,
    /// The files it holds, each with its bytes and the length of filament its
    /// analysis says tool 0 feeds.
    files: Vec<HeldFile>,
    /// The file a select chose, which a start then prints.
    selected: Option<FileName>,
    /// How many bytes of a held file's download it has written, over every
    /// download.
    download_bytes: usize,
    /// How many downloads of a held file it is still writing: a reader can
    /// hold every byte before the thread writing them has counted the last.
    downloads_writing: usize,
    /// The name of every file whose download it answered from the first byte,
    /// asked for with no `Range`, in the order it answered them.
    whole_downloads: Vec<String>,
    /// How long it holds every download before it answers, as a slow link or
    /// a busy instance would.
    download_delay: core::time::Duration,
    /// A change of state waiting for its request.
    pending: Option<Pending>,
    /// The read of the job to be held next, and when it is to be answered.
    job_read_armed: Option<(u64, HeldRead)>,
    /// Every read of the job being held now.
    job_reads_held: Vec<u64>,
    /// The number the next hold on a read of the job is given.
    next_job_read_hold: u64,
    /// Whether the printer profile says the printer has a heated chamber,
    /// which is what `OctoPrint` sends a chamber target on.
    heated_chamber: bool,
    /// The chamber target `OctoPrint` last sent, which it then reports.
    chamber_target: Option<f64>,
    /// Commands it drops rather than send, each by the text it begins with,
    /// with the reason its terminal gives.
    drops: Vec<(String, String)>,
    /// Every line it sent the printer, in the order it sent them: what the
    /// printer received.
    sent: Vec<String>,
    /// Commands it takes and then never sends nor shows on its terminal, each
    /// by the text it begins with.
    held_back: Vec<String>,
    /// The lines its pause script sends after it pauses a print.
    after_paused: Vec<String>,
    /// The lines its resume script sends before it resumes a print.
    before_resumed: Vec<String>,
    /// Every request to the tool endpoint, as its body.
    tool_requests: Vec<Value>,
    /// The endpoints that refuse every request posted to them, by path.
    refusing_paths: Vec<String>,
}

/// When a read of the job [`ScriptedOctoPrint::holds_next_job_read`] holds is
/// answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldRead {
    /// As the machine stood when the read arrived, and told to its reader only
    /// once released: a read that met the machine before a change and lands
    /// after it.
    AsItArrived,
    /// As the machine stands when the read is released: a reader kept waiting
    /// on the machine, and holding whatever it holds while it waits.
    AsReleased,
}

/// One hold on a read of the job, which only
/// [`ScriptedOctoPrint::releases_job_read`] lets go.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "a held read is answered only once it is released"]
pub struct JobReadHold(u64);

/// One file the stand-in holds.
#[derive(Debug, Clone)]
struct HeldFile {
    /// Its name.
    name: FileName,
    /// Its bytes.
    bytes: Vec<u8>,
    /// The filament its analysis says tool 0 feeds, in millimetres.
    analysed_mm: f64,
    /// What its own record is answered from.
    record: FileRecord,
}

/// What a held file's own record is answered from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileRecord {
    /// The file as it stands, its analysis included.
    Current,
    /// The instance's cache, from before the analysis.
    BeforeAnalysis,
}

/// The endpoints a script has made fail every request they are sent.
#[derive(Debug, Default)]
struct Failing {
    /// The command endpoint, refusing every line.
    commands: bool,
    /// The print-head endpoint, refusing every move and home.
    printhead: bool,
    /// The reads failing at the instance.
    reads: FailingReads,
}

/// The reads a scripted `OctoPrint` fails at the instance.
#[derive(Debug, Default)]
struct FailingReads {
    /// Every read of the printer's state.
    printer: bool,
    /// Every read of the job.
    job: bool,
}

impl FailingReads {
    /// Whether a read of `path` fails.
    fn fails(&self, path: &str) -> bool {
        (self.printer && path.starts_with("/api/printer")) || (self.job && path == "/api/job")
    }
}

/// A scripted `OctoPrint` on a loopback socket.
pub struct ScriptedOctoPrint {
    /// Where it answers.
    address: SocketAddr,
    /// What it holds.
    script: Arc<Mutex<Script>>,
    /// The push sockets open now.
    sockets: Arc<Mutex<Vec<TcpStream>>>,
    /// Set when it should stop accepting.
    stopped: Arc<AtomicBool>,
    /// The accept loop.
    thread: Option<JoinHandle<()>>,
}

impl core::fmt::Debug for ScriptedOctoPrint {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("ScriptedOctoPrint")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl ScriptedOctoPrint {
    /// Start one, idle and operational.
    ///
    /// # Panics
    ///
    /// Panics when no loopback socket can be bound, which is a broken host.
    #[must_use]
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let address = listener.local_addr().expect("the bound address");
        let script = Arc::new(Mutex::new(Script {
            connection: "Operational".to_owned(),
            job: JobScript::idle(),
            tool_targets: vec![0.0],
            bed_target: 0.0,
            position: [0.0; 3],
            answers_position: true,
            failing: Failing::default(),
            bed_refusal: None,
            upgrade: Upgrade::Accepted,
            commands: Vec::new(),
            job_commands: Vec::new(),
            job_requests: Vec::new(),
            tool_actual_c: 25.0,
            printhead: Vec::new(),
            heat_and_speed: Vec::new(),
            requests: Vec::new(),
            api_key: minted("octoprint-key"),
            session: minted("octoprint-session"),
            login_status: 200,
            login_body: None,

            position_reply: None,
            client_opcodes: Vec::new(),
            succeeded: None,
            files: Vec::new(),
            selected: None,
            download_bytes: 0,
            downloads_writing: 0,
            whole_downloads: Vec::new(),
            download_delay: core::time::Duration::ZERO,
            pending: None,
            job_read_armed: None,
            job_reads_held: Vec::new(),
            next_job_read_hold: 0,
            heated_chamber: false,
            chamber_target: None,
            drops: Vec::new(),
            sent: Vec::new(),
            held_back: Vec::new(),
            after_paused: Vec::new(),
            before_resumed: Vec::new(),
            tool_requests: Vec::new(),
            refusing_paths: Vec::new(),
        }));
        let sockets = Arc::new(Mutex::new(Vec::new()));
        let stopped = Arc::new(AtomicBool::new(false));
        let thread = {
            let script = Arc::clone(&script);
            let sockets = Arc::clone(&sockets);
            let stopped = Arc::clone(&stopped);
            thread::spawn(move || {
                for connection in listener.incoming() {
                    if stopped.load(Ordering::SeqCst) {
                        return;
                    }
                    let Ok(connection) = connection else {
                        return;
                    };
                    let script = Arc::clone(&script);
                    let sockets = Arc::clone(&sockets);
                    thread::spawn(move || serve(connection, &script, &sockets));
                }
            })
        };
        Self {
            address,
            script,
            sockets,
            stopped,
            thread: Some(thread),
        }
    }

    /// The base URL an adapter reaches it at.
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The key it admits, drawn when it started.
    #[must_use]
    pub fn api_key(&self) -> String {
        self.held().api_key.clone()
    }

    /// What it holds, held.
    fn held(&self) -> MutexGuard<'_, Script> {
        lock(&self.script)
    }

    /// Report this connection state and this job from now on.
    pub fn reports(&self, connection: &str, job: JobScript) {
        let mut held = self.held();
        connection.clone_into(&mut held.connection);
        held.job = job;
    }

    /// Report this connection state and this job from the next line sent
    /// through the command endpoint on, landing on `landing`'s side of it. A
    /// journey uses it to start a job at a point in the watch's own sequence of
    /// requests — as its probe is sent, or once that probe is answered — rather
    /// than at a moment on the clock that probe may or may not have reached.
    pub fn reports_at_next_command(&self, landing: Landing, connection: &str, job: JobScript) {
        self.held().pending = Some(Pending {
            landing,
            connection: connection.to_owned(),
            job,
        });
    }

    /// Whether a change [`ScriptedOctoPrint::reports_at_next_command`] holds is still waiting
    /// for its request.
    #[must_use]
    pub fn reporting_pending(&self) -> bool {
        self.held().pending.is_some()
    }

    /// Record a print of `file`, of `size` bytes, as having just succeeded:
    /// what `OctoPrint`'s file history says once it ran a print of it to the
    /// end, answered at `GET /api/files/local/<file>`.
    ///
    /// # Panics
    ///
    /// Panics when the host's clock reads before the epoch, which is a broken
    /// host.
    pub fn records_a_success(&self, file: &str, size: i64) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock reads after the epoch")
            .as_secs_f64();
        self.held().succeeded = Some((file.to_owned(), size, now));
    }

    /// Hold `bytes` as a file of the instance's own storage named `name`,
    /// analysed as feeding tool 0 `analysed_mm` of filament: answered at
    /// `GET /api/files/local/<name>` with a download link, downloaded from
    /// that link honouring a suffix `Range` as `OctoPrint`'s own file handler
    /// does, and selectable and startable as `OctoPrint` selects and starts
    /// one.
    ///
    /// # Panics
    ///
    /// Panics when `name` is no file name the printer API accepts.
    pub fn holds_file(&self, name: &str, bytes: Vec<u8>, analysed_mm: f64) {
        let name = FileName::new(name).expect("a held file is one the printer API can name");
        let mut held = self.held();
        held.files.retain(|file| file.name != name);
        held.files.push(HeldFile {
            name,
            bytes,
            analysed_mm,
            record: FileRecord::Current,
        });
    }

    /// Answer the held file `name`'s own record as it stood before its
    /// analysis from now on, while a forced listing shows the analysis: what
    /// `OctoPrint` 1.11.8 does when an analysis is written within the same tick
    /// of the file system's clock as the last read of the record.
    ///
    /// # Panics
    ///
    /// Panics when it holds no such file.
    pub fn keeps_a_stale_record_of(&self, name: &str) {
        self.held()
            .files
            .iter_mut()
            .find(|file| file.name.as_str() == name)
            .expect("a stale record is one of a held file")
            .record = FileRecord::BeforeAnalysis;
    }

    /// How many bytes of held files' downloads it has written, over every
    /// download it served — read once every download it is writing has
    /// finished, because the reader can have taken a download's last byte
    /// before the thread writing it counted it. A download still writing after
    /// [`SETTLE`] is read as it stands.
    #[must_use]
    pub fn download_bytes(&self) -> usize {
        let deadline = std::time::Instant::now() + SETTLE;
        loop {
            let held = self.held();
            if held.downloads_writing == 0 || std::time::Instant::now() >= deadline {
                return held.download_bytes;
            }
            drop(held);
            thread::sleep(core::time::Duration::from_millis(2));
        }
    }

    /// Hold the next read of the job until it is released, answered as
    /// `answered` says.
    ///
    /// # Panics
    ///
    /// Panics when another hold is still waiting for its read: one read is
    /// held to be armed at a time.
    pub fn holds_next_job_read(&self, answered: HeldRead) -> JobReadHold {
        let mut held = self.held();
        assert!(
            held.job_read_armed.is_none(),
            "another hold is still waiting for its read of the job"
        );
        let ticket = held.next_job_read_hold;
        held.next_job_read_hold += 1;
        held.job_read_armed = Some((ticket, answered));
        JobReadHold(ticket)
    }

    /// Whether `hold`'s read has arrived and is being held now.
    #[must_use]
    pub fn is_holding(&self, hold: &JobReadHold) -> bool {
        self.held().job_reads_held.contains(&hold.0)
    }

    /// Whether a hold is waiting for the next read of the job to arrive.
    #[must_use]
    pub fn awaits_a_job_read(&self) -> bool {
        self.held().job_read_armed.is_some()
    }

    /// Let `hold`'s read be answered, or hold no read for it if none came.
    pub fn releases_job_read(&self, released: &JobReadHold) {
        let ticket = released.0;
        let mut held = self.held();
        held.job_reads_held.retain(|id| *id != ticket);
        if held.job_read_armed.is_some_and(|(id, _)| id == ticket) {
            held.job_read_armed = None;
        }
    }

    /// Hold every download this long before answering it.
    pub fn delays_downloads(&self, delay: core::time::Duration) {
        self.held().download_delay = delay;
    }

    /// How many downloads of one held file it answered from the file's first
    /// byte, asked for with no `Range` — every read of a file's G-code from
    /// its start, however far the reader went.
    #[must_use]
    pub fn whole_downloads(&self, file: &str) -> usize {
        self.held()
            .whole_downloads
            .iter()
            .filter(|name| name.as_str() == file)
            .count()
    }

    /// How many times a file's history was read, at
    /// `GET /api/files/local/<file>`.
    #[must_use]
    pub fn history_reads(&self, file: &str) -> usize {
        let asked = format!("GET /api/files/local/{file}");
        self.held()
            .requests
            .iter()
            .filter(|request| request.starts_with(&asked))
            .count()
    }

    /// Have the printer profile say the printer has a heated chamber, or that
    /// it has none — `OctoPrint`'s own default — from now on.
    ///
    /// With none, `OctoPrint` 1.11.8 sends no `M141` or `M191`, whoever asked:
    /// its terminal says `Not sending "M141 S35", printer profile has no
    /// heated chamber`, and its chamber endpoint answers `409`.
    pub fn has_heated_chamber(&self, heated: bool) {
        self.held().heated_chamber = heated;
    }

    /// Drop every command beginning with `prefix` from now on, rather than
    /// send it, saying `why` on the terminal as `OctoPrint` says it of a
    /// command it will not send. Its endpoint still answers a success.
    pub fn drops_commands(&self, prefix: &str, why: &str) {
        self.held().drops.push((prefix.to_owned(), why.to_owned()));
    }

    /// Take every command beginning with `prefix` from now on and then neither
    /// send it nor show it on the terminal, as an instance whose queue never
    /// passes a line on does. Its endpoint still answers a success.
    pub fn holds_back_commands(&self, prefix: &str) {
        self.held().held_back.push(prefix.to_owned());
    }

    /// Stop dropping and holding back commands: every one is sent again.
    pub fn sends_every_command(&self) {
        let mut held = self.held();
        held.drops.clear();
        held.held_back.clear();
    }

    /// Refuse every feedrate from now on with a `409`, as an instance refuses
    /// a request its printer cannot take, or take them again.
    pub fn refuses_feedrates(&self, refuses: bool) {
        self.refuses_posts_to(PRINTHEAD_PATH, refuses);
    }

    /// Refuse every request to the tool endpoint — each target and each
    /// flowrate — from now on with a `409`, or take them again.
    pub fn refuses_tool_requests(&self, refuses: bool) {
        self.refuses_posts_to(TOOL_PATH, refuses);
    }

    /// Refuse every request posted to `path` from now on, or take them again.
    fn refuses_posts_to(&self, path: &str, refuses: bool) {
        let mut held = self.held();
        held.refusing_paths.retain(|held| held != path);
        if refuses {
            held.refusing_paths.push(path.to_owned());
        }
    }

    /// Have its pause script send `after_paused` once it pauses a print, and
    /// its resume script send `before_resumed` before it resumes one, as
    /// `OctoPrint`'s `afterPrintPaused` and `beforePrintResumed` scripts do;
    /// its settings answer both.
    pub fn pause_scripts(&self, after_paused: &[&str], before_resumed: &[&str]) {
        let mut held = self.held();
        held.after_paused = after_paused.iter().map(|line| (*line).to_owned()).collect();
        held.before_resumed = before_resumed
            .iter()
            .map(|line| (*line).to_owned())
            .collect();
    }

    /// Send the printer these lines of the file it is printing, as
    /// `OctoPrint` sends a file's lines: each is sent, or dropped by the same
    /// rules its command endpoint applies, and the terminal shows which.
    pub fn sends_from_file(&self, lines: &[&str]) {
        let mut held = self.held();
        let shown: Vec<String> = lines.iter().map(|line| queued(&mut held, line)).collect();
        drop(held);
        let shown: Vec<&str> = shown
            .iter()
            .filter(|line| !line.is_empty())
            .map(String::as_str)
            .collect();
        broadcast_to(&self.sockets, &current_with(&shown));
    }

    /// Every line sent to the printer, in the order it was sent: what the
    /// printer received, through the command endpoint, the chamber endpoint
    /// or the file. A line `OctoPrint` dropped is not one of them.
    #[must_use]
    pub fn printer_received(&self) -> Vec<String> {
        self.held().sent.clone()
    }

    /// Report these heater targets from now on: `tool_c` for every tool.
    pub fn targets(&self, tool_c: f64, bed_c: f64) {
        let mut held = self.held();
        held.tool_targets.fill(tool_c);
        held.bed_target = bed_c;
    }

    /// Report this many tools from now on, each targeting `tool_c`: none is a
    /// printer whose read names no tool at all.
    pub fn has_tools(&self, count: usize, tool_c: f64) {
        self.held().tool_targets = vec![tool_c; count];
    }

    /// Refuse every bed target from now on, as a printer whose bed heater is
    /// faulted does, or take them again.
    pub fn refuses_bed_targets(&self, refuses: bool) {
        self.held().bed_refusal = refuses.then_some(409);
    }

    /// Answer every bed target with `status` from now on: `501` is an
    /// instance that implements no bed target at all.
    pub fn answers_bed_targets_with(&self, status: u16) {
        self.held().bed_refusal = Some(status);
    }

    /// Fail every read of the printer's state from now on with a `500`, as an
    /// instance whose own printer plugin has crashed does, or answer them
    /// again.
    pub fn fails_printer_reads(&self, fails: bool) {
        self.held().failing.reads.printer = fails;
    }

    /// Fail every read of the job from now on with a `500`, as an instance
    /// whose own job handling has crashed does, or answer them again.
    pub fn fails_job_reads(&self, fails: bool) {
        self.held().failing.reads.job = fails;
    }

    /// Refuse every print-head move and home from now on, as a machine whose
    /// endstop fails does, or take them again.
    pub fn refuses_printhead(&self, refuses: bool) {
        self.held().failing.printhead = refuses;
    }

    /// Put the head here.
    pub fn moves_head_to(&self, position: [f64; 3]) {
        self.held().position = position;
    }

    /// Refuse every line sent through the command endpoint from now on, or
    /// take them again.
    pub fn refuses_commands(&self, refuses: bool) {
        self.held().failing.commands = refuses;
    }

    /// Answer `M114` on the push socket, or not.
    pub fn answers_position(&self, answers: bool) {
        self.held().answers_position = answers;
    }

    /// Answer the passive login with this status from now on.
    pub fn answers_login_with(&self, status: u16) {
        self.held().login_status = status;
    }

    /// Answer a successful passive login with this body rather than a session.
    pub fn answers_login_body(&self, body: &str) {
        self.held().login_body = Some(body.to_owned());
    }

    /// Answer the upgrade leaving out its `Upgrade` and `Connection` headers,
    /// or with them.
    pub fn answers_a_bare_upgrade(&self, bare: bool) {
        self.held().upgrade = if bare {
            Upgrade::Bare
        } else {
            Upgrade::Accepted
        };
    }

    /// Answer the upgrade with a head that never ends — one header line far
    /// longer than any upgrade answer, never followed by the blank line — or
    /// as `OctoPrint` answers it.
    pub fn answers_an_endless_upgrade(&self, endless: bool) {
        self.held().upgrade = if endless {
            Upgrade::Endless
        } else {
            Upgrade::Accepted
        };
    }

    /// Answer the upgrade with an accept matching no key, or with the right one.
    pub fn answers_a_wrong_accept(&self, wrong: bool) {
        self.held().upgrade = if wrong {
            Upgrade::WrongAccept
        } else {
            Upgrade::Accepted
        };
    }

    /// Answer `M114` with this terminal line rather than the head's position.
    pub fn answers_position_with(&self, line: &str) {
        self.held().position_reply = Some(line.to_owned());
    }

    /// Write these bytes, exactly, on every open push socket: a frame of the
    /// journey's own making, well-formed or not.
    pub fn pushes_raw(&self, bytes: &[u8]) {
        lock(&self.sockets).retain_mut(|socket| socket.write_all(bytes).is_ok());
    }

    /// The opcode of every frame a client sent on a push socket, in order.
    #[must_use]
    pub fn client_opcodes(&self) -> Vec<u8> {
        self.held().client_opcodes.clone()
    }

    /// Refuse the push socket's upgrade from now on, or admit it again.
    pub fn refuses_sockets(&self, refuses: bool) {
        self.held().upgrade = if refuses {
            Upgrade::Refused
        } else {
            Upgrade::Accepted
        };
    }

    /// Push one event, of `OctoPrint`'s own type and payload, on every open
    /// push socket.
    pub fn pushes_event(&self, kind: &str, payload: &Value) {
        self.broadcast(&json!({ "event": { "type": kind, "payload": payload } }));
    }

    /// Push these terminal lines on every open push socket.
    pub fn pushes_logs(&self, lines: &[&str]) {
        broadcast_to(&self.sockets, &current_with(lines));
    }

    /// One message, on every open push socket.
    fn broadcast(&self, message: &Value) {
        broadcast_to(&self.sockets, message);
    }

    /// Close every open push socket.
    pub fn drops_sockets(&self) {
        let mut sockets = lock(&self.sockets);
        for socket in sockets.drain(..) {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    /// How many push sockets are open now.
    #[must_use]
    pub fn open_sockets(&self) -> usize {
        lock(&self.sockets).len()
    }

    /// Every line sent through the command endpoint, with whether a job was
    /// printing as it arrived.
    #[must_use]
    pub fn commands(&self) -> Vec<(String, bool)> {
        self.held().commands.clone()
    }

    /// Every job command received.
    #[must_use]
    pub fn job_commands(&self) -> Vec<String> {
        self.held().job_commands.clone()
    }

    /// Every job request received — each pause, resume and cancel — as its
    /// body: a pause and a resume are both the `pause` command, told apart by
    /// their `action`.
    #[must_use]
    pub fn job_requests(&self) -> Vec<Value> {
        self.held().job_requests.clone()
    }

    /// Report every tool's heater reading this temperature from now on.
    pub fn tools_read(&self, actual_c: f64) {
        self.held().tool_actual_c = actual_c;
    }

    /// Every print-head request received — each move and home — as its body.
    #[must_use]
    pub fn printhead_requests(&self) -> Vec<Value> {
        self.held().printhead.clone()
    }

    /// Where the head is now.
    #[must_use]
    pub fn head(&self) -> [f64; 3] {
        self.held().position
    }

    /// Tool 0's and the bed's targets now: tool 0's is zero when it reports
    /// no tool.
    #[must_use]
    pub fn reported_targets(&self) -> (f64, f64) {
        let held = self.held();
        (
            held.tool_targets.first().copied().unwrap_or_default(),
            held.bed_target,
        )
    }

    /// How many tool-target requests it has received, whichever tools each
    /// named: a request for a tool it does not report changes nothing a read
    /// shows, and is still a request.
    #[must_use]
    pub fn tool_target_requests(&self) -> usize {
        self.held()
            .tool_requests
            .iter()
            .filter(|request| request["command"] == "target")
            .count()
    }

    /// How many reads of the job it has received: the read a watch takes the
    /// printer's state from.
    #[must_use]
    pub fn job_reads(&self) -> usize {
        self.held()
            .requests
            .iter()
            .filter(|request| request.as_str() == "GET /api/job")
            .count()
    }

    /// Every tool's target now, tool 0 first.
    #[must_use]
    pub fn tool_targets(&self) -> Vec<f64> {
        self.held().tool_targets.clone()
    }

    /// Every tool 0 target and every feedrate it received, in the order it
    /// received them: what says which of the two a printer was sent first.
    #[must_use]
    pub fn heat_and_speed(&self) -> Vec<HeatOrSpeed> {
        self.held().heat_and_speed.clone()
    }

    /// Every request received, as `METHOD path`.
    #[must_use]
    pub fn requests(&self) -> Vec<String> {
        self.held().requests.clone()
    }
}

impl Drop for ScriptedOctoPrint {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        {
            let mut held = self.held();
            held.job_read_armed = None;
            held.job_reads_held.clear();
        }
        self.drops_sockets();
        let _ = TcpStream::connect(self.address);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// One lock, whatever a panicking holder left.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A `current` message carrying these terminal lines.
fn current_with(lines: &[&str]) -> Value {
    json!({ "current": { "logs": lines, "messages": [] } })
}

/// One message on every open push socket, dropping the ones that will not take
/// it.
fn broadcast_to(sockets: &Mutex<Vec<TcpStream>>, message: &Value) {
    let frame = text_frame(&message.to_string());
    lock(sockets).retain_mut(|socket| socket.write_all(&frame).is_ok());
}

/// One unmasked, final text frame, as a server sends it.
fn text_frame(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut frame = vec![0x81_u8];
    match u16::try_from(bytes.len()) {
        Ok(length) if length < 126 => frame.push(u8::try_from(length).unwrap_or(0)),
        Ok(length) => {
            frame.push(126);
            frame.extend_from_slice(&length.to_be_bytes());
        }
        Err(_) => {
            frame.push(127);
            frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(bytes);
    frame
}

/// One request read off a connection: its method, path, headers and body.
struct Request {
    /// The method.
    method: String,
    /// The path, query included.
    path: String,
    /// Each header, its name lowercased.
    headers: Vec<(String, String)>,
    /// The body.
    body: Vec<u8>,
}

impl Request {
    /// One header's value.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Read one request, or nothing when the connection carries none.
fn read_request(connection: &mut TcpStream) -> Option<Request> {
    let mut buffered = Vec::new();
    let split = loop {
        if let Some(split) = buffered.windows(4).position(|window| window == b"\r\n\r\n") {
            break split;
        }
        let mut piece = [0_u8; 4096];
        let read = connection.read(&mut piece).ok()?;
        if read == 0 {
            return None;
        }
        buffered.extend_from_slice(&piece[..read]);
    };
    let head = String::from_utf8_lossy(&buffered[..split]).into_owned();
    let mut body = buffered[split + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let mut words = lines.next()?.split(' ');
    let method = words.next()?.to_owned();
    let path = words.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    while body.len() < length {
        let mut piece = [0_u8; 4096];
        let read = connection.read(&mut piece).ok()?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&piece[..read]);
    }
    Some(Request {
        method,
        path,
        headers,
        body,
    })
}

/// Answer one connection: one request, or the push socket it upgrades to.
fn serve(mut connection: TcpStream, script: &Mutex<Script>, sockets: &Mutex<Vec<TcpStream>>) {
    let Some(request) = read_request(&mut connection) else {
        return;
    };
    lock(script)
        .requests
        .push(format!("{} {}", request.method, request.path));
    if request.path.ends_with(crate::push::SOCKET_PATH) {
        upgrade(connection, &request, script, sockets);
        return;
    }
    let admitted = request.header("x-api-key") == Some(lock(script).api_key.as_str());
    if admitted && request.method == "GET" && request.path.starts_with(DOWNLOAD_PATH) {
        download(connection, &request, script);
        return;
    }
    let (status, body) = if admitted {
        let commanded = format!("{} {}", request.method, request.path) == COMMAND_REQUEST;
        if commanded {
            land(script, Landing::Before);
        }
        let armed = (request.method == "GET" && request.path == "/api/job")
            .then(|| lock(script).job_read_armed.take())
            .flatten();
        if let Some((id, HeldRead::AsReleased)) = armed {
            hold_until_released(script, id);
        }
        let answered = answer(&request, script, sockets);
        if commanded {
            land(script, Landing::After);
        }
        if let Some((id, HeldRead::AsItArrived)) = armed {
            hold_until_released(script, id);
        }
        answered
    } else {
        (403, r#"{"error":"Forbidden"}"#.to_owned())
    };
    let reply = format!(
        "HTTP/1.1 {status} .\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = connection.write_all(reply.as_bytes());
    let _ = connection.flush();
}

/// Hold one read of the job until its hold is released.
fn hold_until_released(script: &Mutex<Script>, ticket: u64) {
    lock(script).job_reads_held.push(ticket);
    while lock(script).job_reads_held.contains(&ticket) {
        thread::sleep(core::time::Duration::from_millis(2));
    }
}

/// Report the change waiting for the command endpoint on `landing`'s side of
/// the request it is answering, if one is.
fn land(script: &Mutex<Script>, landing: Landing) {
    let mut held = lock(script);
    let due = held
        .pending
        .as_ref()
        .is_some_and(|pending| pending.landing == landing);
    if let Some(pending) = due.then(|| held.pending.take()).flatten() {
        held.connection = pending.connection;
        held.job = pending.job;
    }
}

/// Whether a connection state is one `GET /api/printer` refuses.
fn not_operational(connection: &str) -> bool {
    connection.starts_with("Closed") || connection.starts_with("Offline") || connection == "Error"
}

/// Whether a connection state is one `OctoPrint` sets no state flag for: a
/// serial connection still being opened, which is neither operational nor
/// closed.
fn connecting(connection: &str) -> bool {
    connection.starts_with("Connecting") || connection.starts_with("Detecting")
}

/// The status and body one REST request is answered with.
fn answer(
    request: &Request,
    script: &Mutex<Script>,
    sockets: &Mutex<Vec<TcpStream>>,
) -> (u16, String) {
    let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
    let mut held = lock(script);
    if let Some(answered) = held_files_answer(request, &mut held, &body) {
        return answered;
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/api/login") => match held.login_status {
            200 => (
                200,
                held.login_body.clone().unwrap_or_else(|| {
                    json!({ "name": "standin", "session": held.session }).to_string()
                }),
            ),
            status => (status, r#"{"error":"refused"}"#.to_owned()),
        },
        ("GET", "/api/connection") => (
            200,
            json!({ "current": { "state": held.connection, "port": "VIRTUAL" } }).to_string(),
        ),
        ("GET", path) if held.failing.reads.fails(path) => {
            (500, r#"{"error":"Internal server error"}"#.to_owned())
        }
        ("GET", path) if path.starts_with("/api/printer") => printer_body(&held),
        ("GET", "/api/job") => (200, job_body(&held.job).to_string()),
        ("POST", "/api/job") => job_commanded(held, sockets, body),
        ("GET", "/api/settings") => (200, settings_body(&held).to_string()),
        ("POST", path) if held.refusing_paths.iter().any(|refused| refused == path) => {
            (409, r#"{"error":"Printer is not operational"}"#.to_owned())
        }
        ("POST", "/api/printer/command") if held.failing.commands => {
            (409, r#"{"error":"Printer is not operational"}"#.to_owned())
        }
        ("POST", "/api/printer/command") => commanded(held, sockets, &body),
        ("POST", "/api/printer/chamber") => chamber_targeted(held, sockets, &body),
        // A move or a home, which a printing job refuses, as `OctoPrint`
        // does.
        // `OctoPrint` sends a feedrate as the line `M220 S<percent>`, which its
        // terminal shows going out as it shows any other.
        ("POST", "/api/printer/printhead") if body["command"] == "feedrate" => {
            feedrate_taken(held, sockets, body)
        }
        ("POST", "/api/printer/printhead") if held.failing.printhead => (
            400,
            r#"{"error":"Homing failed: endstop not hit"}"#.to_owned(),
        ),
        ("POST", "/api/printer/printhead") if held.job.state == "Printing" => (
            409,
            r#"{"error":"Printer is currently printing"}"#.to_owned(),
        ),
        ("POST", "/api/printer/printhead") => moved(&mut held, body),
        ("POST", "/api/printer/tool") => tool_targeted(held, sockets, &body),
        ("POST", "/api/printer/bed") if held.bed_refusal == Some(501) => {
            (501, r#"{"error":"Not implemented"}"#.to_owned())
        }
        ("POST", "/api/printer/bed") if held.bed_refusal.is_some() => {
            (409, r#"{"error":"Bed heater is faulted"}"#.to_owned())
        }
        ("POST", "/api/printer/bed") => {
            if let Some(target) = body["target"].as_f64() {
                held.bed_target = target;
            }
            (204, String::new())
        }
        ("GET", path) if path.starts_with("/api/files?") => {
            (200, json!({ "files": [] }).to_string())
        }
        ("GET", path) if path.starts_with(LOCAL_FILES) => {
            let asked = &path[LOCAL_FILES.len()..];
            match &held.succeeded {
                Some((file, size, at)) if file == asked => (
                    200,
                    json!({
                        "name": file,
                        "origin": "local",
                        "type": "machinecode",
                        "size": size,
                        "prints": {
                            "success": 1,
                            "failure": 0,
                            "last": { "date": at, "success": true },
                        },
                    })
                    .to_string(),
                ),
                _ => (404, r#"{"error":"Not found"}"#.to_owned()),
            }
        }
        _ => (404, r#"{"error":"Not found"}"#.to_owned()),
    }
}

/// A pause, a resume or a cancel of the job: each recorded, a cancel setting
/// the job down, and a pause or a resume sending what its script sends, as
/// `OctoPrint`'s `afterPrintPaused` and `beforePrintResumed` scripts do.
fn job_commanded(
    mut held: MutexGuard<'_, Script>,
    sockets: &Mutex<Vec<TcpStream>>,
    body: Value,
) -> (u16, String) {
    let command = body["command"].as_str().unwrap_or_default().to_owned();
    if command == "cancel" {
        "Operational".clone_into(&mut held.job.state);
        held.job.completion = None;
        held.job.filepos = None;
        "Operational".clone_into(&mut held.connection);
    }
    let script = match (command.as_str(), body["action"].as_str()) {
        ("pause", Some("resume")) => held.before_resumed.clone(),
        ("pause", _) => held.after_paused.clone(),
        _ => Vec::new(),
    };
    held.job_commands.push(command);
    held.job_requests.push(body);
    let shown: Vec<String> = script.iter().map(|line| queued(&mut held, line)).collect();
    drop(held);
    for line in &shown {
        shows(sockets, line);
    }
    (204, String::new())
}

/// What `GET /api/settings` answers, as far as a journey scripts it: the
/// scripts sent around a pause and a resume.
fn settings_body(held: &Script) -> Value {
    json!({
        "scripts": {
            "gcode": {
                "afterPrintPaused": held.after_paused.join("\n"),
                "beforePrintResumed": held.before_resumed.join("\n"),
            },
        },
    })
}

/// Where a file of the instance's own storage is read and selected.
const LOCAL_FILES: &str = "/api/files/local/";

/// Where the instance's own storage is listed past its caches.
const LOCAL_FILES_AFRESH: &str = "/api/files/local?force=true";

/// Where a file of the instance's own storage is downloaded from.
const DOWNLOAD_PATH: &str = "/downloads/files/local/";

/// What a request about a held file is answered with — reading its facts,
/// selecting it, or starting the one selected — and nothing for any other.
fn held_files_answer(request: &Request, held: &mut Script, body: &Value) -> Option<(u16, String)> {
    let path = request.path.as_str();
    let holds = |held: &Script, name: &str| {
        held.files
            .iter()
            .find(|file| file.name.as_str() == name)
            .cloned()
    };
    match (request.method.as_str(), path.strip_prefix(LOCAL_FILES)) {
        ("GET", Some(name)) => {
            let file = holds(held, name)?;
            let mut record = held_file_body(&file, request.header("host"));
            if file.record == FileRecord::BeforeAnalysis
                && let Some(fields) = record.as_object_mut()
            {
                fields.remove("gcodeAnalysis");
            }
            Some((200, record.to_string()))
        }
        ("GET", None) if path == LOCAL_FILES_AFRESH => {
            let listed: Vec<Value> = held
                .files
                .iter()
                .map(|file| held_file_body(file, request.header("host")))
                .collect();
            Some((200, json!({ "files": listed }).to_string()))
        }
        ("POST", Some(name)) if body["command"] == "select" => {
            held.selected = Some(holds(held, name)?.name);
            Some((204, String::new()))
        }
        ("POST", None) if path == "/api/job" && body["command"] == "start" => {
            let file = holds(held, held.selected.as_ref()?.as_str())?;
            let size = i64::try_from(file.bytes.len()).unwrap_or(i64::MAX);
            held.job = JobScript::printing(file.name.as_str(), size, 0, 0);
            "Printing".clone_into(&mut held.connection);
            held.job_commands.push("start".to_owned());
            Some((204, String::new()))
        }
        _ => None,
    }
}

/// What `GET /api/files/local/<name>` answers for a held file: its size, its
/// analysis and its download link, spelled absolute with the host the request
/// reached it by, as `OctoPrint` spells it.
fn held_file_body(file: &HeldFile, host: Option<&str>) -> Value {
    json!({
        "name": file.name.as_str(),
        "origin": "local",
        "type": "machinecode",
        "size": file.bytes.len(),
        "gcodeAnalysis": {
            "filament": { "tool0": { "length": file.analysed_mm, "volume": 0.0 } },
        },
        "refs": {
            "download": format!(
                "http://{}{DOWNLOAD_PATH}{}",
                host.unwrap_or("127.0.0.1"),
                file.name
            ),
        },
    })
}

/// Answer one download of a held file: the bytes a suffix `Range` asks for
/// with `206 Partial Content`, as `OctoPrint`'s file handler answers one, and
/// the whole file without one — counting every byte written.
fn download(mut connection: TcpStream, request: &Request, script: &Mutex<Script>) {
    let asked = &request.path[DOWNLOAD_PATH.len()..];
    let Some(file) = lock(script)
        .files
        .iter()
        .find(|file| file.name.as_str() == asked)
        .cloned()
    else {
        let _ = connection
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return;
    };
    let _writing = Writing::begun(script);
    let size = file.bytes.len();
    let suffix = request
        .header("range")
        .and_then(|range| range.strip_prefix("bytes=-"))
        .and_then(|count| count.parse::<usize>().ok());
    let (status, from) = match suffix {
        Some(count) if count < size => ("206 Partial Content", size - count),
        _ => ("200 OK", 0),
    };
    if request.header("range").is_none() {
        lock(script)
            .whole_downloads
            .push(file.name.as_str().to_owned());
    }
    let delay = lock(script).download_delay;
    thread::sleep(delay);
    let body = &file.bytes[from..];
    let range = if from > 0 {
        format!("Content-Range: bytes {from}-{}/{size}\r\n", size - 1)
    } else {
        String::new()
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n{range}\
         Connection: close\r\n\r\n",
        body.len()
    );
    if connection.write_all(head.as_bytes()).is_err() {
        return;
    }
    // Written a piece at a time, each piece counted once it is written, so a
    // reader that stops early is charged only what reached it.
    for piece in body.chunks(4096) {
        if connection.write_all(piece).is_err() {
            return;
        }
        lock(script).download_bytes += piece.len();
    }
    let _ = connection.flush();
}

/// How long [`ScriptedOctoPrint::download_bytes`] waits for the downloads it
/// is writing to finish.
const SETTLE: core::time::Duration = core::time::Duration::from_secs(10);

/// One download being written, counted in `downloads_writing` from when it
/// begins until it is dropped, whichever way the writing ends.
struct Writing<'script>(&'script Mutex<Script>);

impl<'script> Writing<'script> {
    /// Count a download as being written.
    fn begun(script: &'script Mutex<Script>) -> Self {
        lock(script).downloads_writing += 1;
        Self(script)
    }
}

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        lock(self.0).downloads_writing -= 1;
    }
}

/// Lines sent through the command endpoint, each recorded with whether a job
/// was printing, and an `M114` answered on the push socket.
fn commanded(
    mut held: MutexGuard<'_, Script>,
    sockets: &Mutex<Vec<TcpStream>>,
    body: &Value,
) -> (u16, String) {
    // `OctoPrint` flags a job still pausing as pausing and not printing, and
    // one still resuming as resuming and printing.
    let printing = held.job.state == "Printing" || held.job.state == "Resuming";
    let mut lines: Vec<String> = body["commands"]
        .as_array()
        .map(|lines| {
            lines
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    // One command with its parameters substituted, as `OctoPrint` substitutes
    // them by name.
    if let Some(command) = body["command"].as_str() {
        let mut line = command.to_owned();
        if let Some(parameters) = body["parameters"].as_object() {
            for (name, value) in parameters {
                let value = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned);
                line = line.replace(&format!("%({name})s"), &value);
            }
        }
        lines.push(line);
    }
    let answer = lines.iter().any(|line| line == "M114") && held.answers_position;
    let [x, y, z] = held.position;
    let reply = held
        .position_reply
        .clone()
        .unwrap_or_else(|| format!("Recv: X:{x:.2} Y:{y:.2} Z:{z:.2} E:0.00 Count X:0 Y:0 Z:0"));
    let mut shown = Vec::new();
    for line in lines {
        held.commands.push((line.clone(), printing));
        if line == "M114" {
            held.sent.push(line);
        } else {
            shown.push(queued(&mut held, &line));
        }
    }
    drop(held);
    let shown: Vec<&str> = shown
        .iter()
        .filter(|line| !line.is_empty())
        .map(String::as_str)
        .collect();
    if !shown.is_empty() {
        broadcast_to(sockets, &current_with(&shown));
    }
    if answer {
        broadcast_to(sockets, &current_with(&["Send: M114", &reply]));
    }
    (204, String::new())
}

/// A feedrate, taken and sent as `OctoPrint` sends one: as the line
/// `M220 S<percent>`, which its terminal shows going out as it shows any other.
fn feedrate_taken(
    mut held: MutexGuard<'_, Script>,
    sockets: &Mutex<Vec<TcpStream>>,
    body: Value,
) -> (u16, String) {
    let percent = body["factor"].as_f64();
    held.printhead.push(body);
    if let Some(percent) = percent {
        let shown = queued(&mut held, &format!("M220 S{}", whole(percent)));
        if shown.starts_with(SENT_PREFIX) {
            held.heat_and_speed.push(HeatOrSpeed::Speed { percent });
        }
        drop(held);
        shows(sockets, &shown);
    }
    (204, String::new())
}

/// One tool 0 target or one feedrate the scripted printer received.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HeatOrSpeed {
    /// A target for tool 0, in degrees Celsius.
    Nozzle {
        /// The target.
        target_c: f64,
    },
    /// A feedrate, in percent.
    Speed {
        /// The feedrate.
        percent: f64,
    },
}

/// The tools' targets, each sent as `OctoPrint` sends one, `M104 S<c>` with
/// `T<tool>` before it on a printer of more than one tool, and the flowrate,
/// sent as `M221 S<percent>`: a tool the printer does not report is taken and
/// changes nothing, as `OctoPrint` takes it, and a target that does not go out
/// changes nothing the printer holds.
fn tool_targeted(
    mut held: MutexGuard<'_, Script>,
    sockets: &Mutex<Vec<TcpStream>>,
    body: &Value,
) -> (u16, String) {
    held.tool_requests.push(body.clone());
    let mut shown = Vec::new();
    if body["command"] == "flowrate" {
        if let Some(percent) = body["factor"].as_f64() {
            shown.push(queued(&mut held, &format!("M221 S{}", whole(percent))));
        }
    } else {
        let targets = held.tool_targets.len();
        for tool in 0..targets {
            let Some(target) = body["targets"][format!("tool{tool}")].as_f64() else {
                continue;
            };
            let line = if targets > 1 {
                format!("M104 T{tool} S{}", whole(target))
            } else {
                format!("M104 S{}", whole(target))
            };
            let went = queued(&mut held, &line);
            if went.starts_with(SENT_PREFIX) {
                held.tool_targets[tool] = target;
                if tool == 0 {
                    held.heat_and_speed
                        .push(HeatOrSpeed::Nozzle { target_c: target });
                }
            }
            shown.push(went);
        }
    }
    drop(held);
    for line in &shown {
        shows(sockets, line);
    }
    (204, String::new())
}

/// The prefix the terminal shows a line it sent with.
const SENT_PREFIX: &str = "Send: ";

/// Show one terminal line on every open push socket; an empty one is a line
/// the instance held back and shows nothing of.
fn shows(sockets: &Mutex<Vec<TcpStream>>, line: &str) {
    if !line.is_empty() {
        broadcast_to(sockets, &current_with(&[line]));
    }
}

/// A chamber target: refused outright while the printer profile says there is
/// no heated chamber, as `OctoPrint` 1.11.8 refuses one, and otherwise sent as
/// `M141`.
fn chamber_targeted(
    mut held: MutexGuard<'_, Script>,
    sockets: &Mutex<Vec<TcpStream>>,
    body: &Value,
) -> (u16, String) {
    if !held.heated_chamber {
        return (
            409,
            r#"{"error":"Printer does not have a heated chamber"}"#.to_owned(),
        );
    }
    let Some(target) = body["target"].as_f64() else {
        return (400, r#"{"error":"Malformed request"}"#.to_owned());
    };
    let shown = queued(&mut held, &format!("M141 S{}", whole(target)));
    drop(held);
    shows(sockets, &shown);
    (204, String::new())
}

/// What `OctoPrint` does with one line it was given to send, as its terminal
/// shows it: a chamber command while the printer profile says there is no
/// heated chamber is dropped, as is a line a journey said to drop; every other
/// line is sent, and a chamber target sent is the target it reports.
fn queued(held: &mut Script, line: &str) -> String {
    let chamber = ["M141", "M191"]
        .iter()
        .any(|code| line.split_whitespace().next() == Some(code));
    if chamber && !held.heated_chamber {
        return format!("Warn: Not sending \"{line}\", printer profile has no heated chamber");
    }
    if let Some((_, why)) = held
        .drops
        .iter()
        .find(|(prefix, _)| line.starts_with(prefix.as_str()))
    {
        return format!("Warn: Not sending \"{line}\", {why}");
    }
    if held
        .held_back
        .iter()
        .any(|prefix| line.starts_with(prefix.as_str()))
    {
        return String::new();
    }
    if chamber {
        held.chamber_target = line
            .split_whitespace()
            .find_map(|word| word.strip_prefix('S').or_else(|| word.strip_prefix('R')))
            .and_then(|value| value.parse().ok());
    }
    held.sent.push(line.to_owned());
    format!("Send: {line}")
}

/// A target as `OctoPrint` writes it into a command: whole degrees.
fn whole(target: f64) -> String {
    format!("{:.0}", target.round())
}

/// One move or home of the print head: a jog moves Z from where it is and X
/// and Y to a place when it says so, and a home puts the axes it names at zero.
fn moved(held: &mut Script, body: Value) -> (u16, String) {
    let mut at = held.position;
    match body["command"].as_str() {
        Some("jog") => {
            let absolute = body["absolute"].as_bool().unwrap_or(false);
            for (index, axis) in ["x", "y", "z"].iter().enumerate() {
                if let Some(value) = body[*axis].as_f64() {
                    at[index] = if absolute { value } else { at[index] + value };
                }
            }
        }
        Some("home") => {
            for (index, axis) in ["x", "y", "z"].iter().enumerate() {
                let named = body["axes"]
                    .as_array()
                    .is_some_and(|axes| axes.iter().any(|named| named == axis));
                if named {
                    at[index] = 0.0;
                }
            }
        }
        _ => return (400, r#"{"error":"Unknown command"}"#.to_owned()),
    }
    held.position = at;
    held.printhead.push(body);
    (204, String::new())
}

/// What `GET /api/printer` answers for what the stand-in holds: `409` for a
/// printer that is not operational, as `OctoPrint` answers it.
fn printer_body(held: &Script) -> (u16, String) {
    if not_operational(&held.connection) {
        return (409, NOT_OPERATIONAL.to_owned());
    }
    let printing = held.job.state == "Printing";
    (
        200,
        json!({
            "state": {
                "text": held.connection,
                "flags": {
                    "operational": !connecting(&held.connection),
                    "printing": printing,
                    "paused": held.job.state == "Paused",
                    "pausing": held.job.state == "Pausing",
                    "resuming": held.job.state == "Resuming",
                    "cancelling": held.job.state == "Cancelling",
                    "error": false,
                    "closedOrError": false,
                },
            },
            "temperature": temperature_body(held),
        })
        .to_string(),
    )
}

/// What `GET /api/printer` answers for the heaters: each tool, then the bed.
fn temperature_body(held: &Script) -> Value {
    let mut heaters = serde_json::Map::new();
    for (tool, target) in held.tool_targets.iter().enumerate() {
        heaters.insert(
            format!("tool{tool}"),
            json!({ "actual": held.tool_actual_c, "target": target, "offset": 0 }),
        );
    }
    heaters.insert(
        "bed".to_owned(),
        json!({ "actual": 25.0, "target": held.bed_target, "offset": 0 }),
    );
    // With a heated chamber, the target it sent and no reading: this
    // printer's firmware reports the chamber in a form `OctoPrint` does not
    // parse.
    if held.heated_chamber
        && let Some(target) = held.chamber_target
    {
        heaters.insert(
            "chamber".to_owned(),
            json!({ "actual": null, "target": target, "offset": 0 }),
        );
    }
    Value::Object(heaters)
}

/// What `GET /api/job` answers for one job.
fn job_body(job: &JobScript) -> Value {
    json!({
        "job": {
            "file": job.file.as_ref().map(|(name, size)| json!({
                "name": name,
                "origin": "local",
                "size": size,
            })),
        },
        "progress": {
            "completion": job.completion,
            "filepos": job.filepos,
            "printTime": job.print_time_s,
            "printTimeLeft": Value::Null,
        },
        "state": job.state,
        "error": job.error,
    })
}

/// Upgrade one connection to a push socket, and keep it open for broadcasts.
fn upgrade(
    mut connection: TcpStream,
    request: &Request,
    script: &Mutex<Script>,
    sockets: &Mutex<Vec<TcpStream>>,
) {
    let answer = lock(script).upgrade;
    if answer == Upgrade::Refused {
        let _ = connection.write_all(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    if request.header("sec-websocket-key") != Some(SOCKET_KEY) {
        let _ = connection.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    if answer == Upgrade::Endless {
        let mut head = b"HTTP/1.1 101 Switching Protocols\r\nX-Filler: ".to_vec();
        head.extend(std::iter::repeat_n(b'a', 128 * 1024));
        let _ = connection.write_all(&head);
        return;
    }
    let accept = if answer == Upgrade::WrongAccept {
        "bm90IHRoZSBhY2NlcHQgZm9yIHRoaXMga2V5"
    } else {
        SOCKET_ACCEPT
    };
    let headers = if answer == Upgrade::Bare {
        ""
    } else {
        "Upgrade: websocket\r\nConnection: Upgrade\r\n"
    };
    let accepted = format!(
        "HTTP/1.1 101 Switching Protocols\r\n{headers}Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    if connection.write_all(accepted.as_bytes()).is_err() {
        return;
    }
    let connected = json!({ "connected": { "version": "1.11.8" } });
    if connection
        .write_all(&text_frame(&connected.to_string()))
        .is_err()
    {
        return;
    }
    let Ok(held) = connection.try_clone() else {
        return;
    };
    let peer = connection.peer_addr().ok();
    lock(sockets).push(held);
    // What the client sends — its authentication, a pong — is read frame by
    // frame and its opcode kept; the read ends when the socket does, and the
    // socket is no longer one of the open ones.
    while let Some(opcode) = client_frame(&mut connection) {
        lock(script).client_opcodes.push(opcode);
    }
    lock(sockets).retain(|socket| socket.peer_addr().ok() != peer);
}

/// The opcode of one masked frame a client sent, its payload read and set
/// aside; nothing once the socket ends.
fn client_frame(connection: &mut TcpStream) -> Option<u8> {
    let mut header = [0_u8; 2];
    connection.read_exact(&mut header).ok()?;
    let length = match header[1] & 0x7F {
        126 => {
            let mut extended = [0_u8; 2];
            connection.read_exact(&mut extended).ok()?;
            u64::from(u16::from_be_bytes(extended))
        }
        127 => {
            let mut extended = [0_u8; 8];
            connection.read_exact(&mut extended).ok()?;
            u64::from_be_bytes(extended)
        }
        short => u64::from(short),
    };
    let mut mask = [0_u8; 4];
    connection.read_exact(&mut mask).ok()?;
    let mut payload = vec![0_u8; usize::try_from(length).ok()?];
    connection.read_exact(&mut payload).ok()?;
    Some(header[0] & 0x0F)
}

/// A real `OctoPrint`'s terminal and serial connection, for the live tiers
/// that put its virtual printer into a stop: a line typed at its terminal —
/// one of the virtual printer's own `!!DEBUG:` triggers, or a move made while
/// no job runs — and the reconnect a stop that went offline needs.
///
/// Compiled under `standin` alone, like the scripted printer: nothing but a
/// test reaches a printer with a line of its own choosing, and the port's own
/// [`PrinterCommand`](printobserver_printer_api::PrinterCommand) vocabulary is
/// closed.
#[derive(Debug, Clone)]
pub struct Terminal {
    /// The instance.
    config: crate::OctoPrintConfig,
}

impl Terminal {
    /// The terminal of the instance one configuration names.
    #[must_use]
    pub const fn new(config: crate::OctoPrintConfig) -> Self {
        Self { config }
    }

    /// One request, answered with its status, or why it was not.
    fn post(&self, path: &str, body: &Value) -> Result<u16, String> {
        let encoded = body.to_string();
        crate::http::send(
            self.config.endpoint(),
            self.config.api_key(),
            crate::http::Method::Post,
            &self.config.endpoint().path(path),
            Some(encoded.as_bytes()),
            self.config.timeout(),
        )
        .map(|response| response.status)
        .map_err(|transport| format!("{transport:?}"))
    }

    /// Type one line at the terminal.
    ///
    /// # Errors
    ///
    /// Answers why the instance did not take it.
    pub fn send(&self, line: &str) -> Result<(), String> {
        match self.post("/api/printer/command", &json!({ "commands": [line] }))? {
            204 => Ok(()),
            status => Err(format!("the terminal answered {status}")),
        }
    }

    /// Connect the printer again, on the connection the instance is
    /// configured with.
    ///
    /// # Errors
    ///
    /// Answers why the instance did not take it.
    pub fn connect(&self) -> Result<(), String> {
        match self.post(
            "/api/connection",
            &json!({ "command": "connect", "autoconnect": true }),
        )? {
            204 => Ok(()),
            status => Err(format!("the connection answered {status}")),
        }
    }
}
