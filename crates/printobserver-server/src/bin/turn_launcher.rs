//! A pass-through in front of a supervision turn's harness, for the real-print replay.
//!
//! Installed under the harness's own name ahead of it on the server's search
//! path, it starts the program named in the `launch.json` beside it with exactly
//! the arguments, input and environment it was handed, and copies that program's
//! output through byte for byte. Nothing the agent sees changes. Beside that it
//! does the two things the replay can learn nowhere else:
//!
//! - it keeps a copy of the output, the one place a run's usage exists, in the
//!   file the replay's control answer names;
//! - it tells the replay when the harness has exited and waits for the answer,
//!   so the replay's stand-ins stand at the next event before the server can
//!   release the print and let its scheduled check fire.
//!
//! A compaction and the operator's harness check are runs too, and a status
//! command is no run at all, so each is told apart from a turn: a turn's exit
//! is what moves the replay, and a turn's start during a start request is a
//! fault in the replay rather than the operator asking whether turns can run.
//!
//! A program rather than a script because the wiring tests that run it are in the
//! gate on every platform, and a Windows harness has to be an executable.

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use printobserver_types::serde::Deserialize;

/// The file beside this program saying what to start and whom to tell.
const LAUNCH_FILE: &str = "launch.json";

/// The file beside this program a failed launch leaves its reason in.
const LOG_FILE: &str = "launcher.log";

/// The status an answer the replay took a report under carries.
const ANSWERED: &str = "200";

/// The things the replay is told about a harness run.
#[derive(Clone, Copy)]
enum Report {
    /// The harness is about to start; the answer is where to keep its output.
    Started,
    /// The harness has exited; the answer is that the replay has moved on.
    Exited,
    /// The harness is about to start compacting a session rather than taking a
    /// turn; the answer is where to keep its output.
    CompactionStarted,
    /// The compacting harness has exited.
    CompactionExited,
    /// The harness is about to take the server's readiness check turn, the one
    /// `printobserver check-harness` asks for; the answer is where to keep its
    /// output.
    CheckStarted,
    /// The checking harness has exited.
    CheckExited,
}

impl Report {
    /// The control path this report is posted to.
    const fn path(self) -> &'static str {
        match self {
            Self::Started => "/started",
            Self::Exited => "/exited",
            Self::CompactionStarted => "/compaction-started",
            Self::CompactionExited => "/compaction-exited",
            Self::CheckStarted => "/check-started",
            Self::CheckExited => "/check-exited",
        }
    }
}

/// The prompt a Claude Code run is started with to compact a session, which is
/// how a compaction is told from a turn: the replay moves to the next event at
/// a turn's exit and at nothing else.
const COMPACT_PROMPT: &str = "/compact";

/// The first argument of the harness's own sign-in status command, which the
/// harness check runs before its turn: no run, so nothing is reported.
const STATUS_COMMAND: &str = "auth";

/// The two arguments a run is handed its whole prompt on its standard input
/// under, as one blob the engine writes and closes.
const TEXT_INPUT: [&str; 2] = ["--input-format", "text"];

/// What a run was handed on its standard input, read whole, when it was handed
/// its prompt there as one blob; none when the harness reads its input itself.
fn text_prompt(arguments: &[String]) -> Result<Option<Vec<u8>>, String> {
    if !arguments.windows(2).any(|pair| pair == TEXT_INPUT) {
        return Ok(None);
    }
    let mut prompt = Vec::new();
    std::io::stdin()
        .read_to_end(&mut prompt)
        .map_err(|error| format!("the prompt could not be read: {error}"))?;
    Ok(Some(prompt))
}

/// One report to the replay's control address, and the body of its answer.
fn tell(control: SocketAddr, report: Report) -> Result<String, String> {
    let failed = |error: std::io::Error| format!("{control} did not answer: {error}");
    let mut stream = TcpStream::connect(control).map_err(failed)?;
    let path = report.path();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nHost: {control}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .map_err(failed)?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).map_err(failed)?;
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .ok_or_else(|| format!("{control} answered {path} with no whole response"))?;
    if head.split_whitespace().nth(1) != Some(ANSWERED) {
        return Err(format!("{control} refused {path}: {head}"));
    }
    let declared = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())?
    });
    if declared != Some(body.len()) {
        return Err(format!("{control} answered {path} with no whole response"));
    }
    Ok(body.to_owned())
}

/// What this launch was told to do, read from the file beside the program.
#[derive(Deserialize)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
struct Launch {
    /// Where the replay's control endpoint answers.
    control: SocketAddr,
    /// The program to start.
    program: PathBuf,
    /// The arguments that precede this launch's own.
    #[serde(default)]
    arguments: Vec<String>,
}

/// The launch file, or why it could not be read.
fn launch() -> Result<Launch, String> {
    let beside = std::env::current_exe()
        .map_err(|error| format!("this program cannot find itself: {error}"))?
        .with_file_name(LAUNCH_FILE);
    let text = std::fs::read_to_string(&beside)
        .map_err(|error| format!("{} is unreadable: {error}", beside.display()))?;
    serde_json::from_str(&text)
        .map_err(|error| format!("{} is no launch file: {error}", beside.display()))
}

/// Start the target with the caller's streams and no report, and answer its status.
fn passed_through(launch: &Launch) -> Result<ExitCode, String> {
    let program = launch.program.display();
    let status = Command::new(&launch.program)
        .args(&launch.arguments)
        .args(std::env::args_os().skip(1))
        .status()
        .map_err(|error| format!("{program} could not be started: {error}"))?;
    Ok(status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .map_or(ExitCode::FAILURE, ExitCode::from))
}

/// Start the target, copy its output through and keep it, and answer its status.
///
/// A prompt already read off the caller's input is handed on as the target's
/// whole input, byte for byte; otherwise the target has the caller's.
fn run(launch: &Launch, record: &Path, prompt: Option<Vec<u8>>) -> Result<ExitCode, String> {
    let program = launch.program.display();
    let mut kept = std::fs::File::create(record)
        .map_err(|error| format!("{} could not be created: {error}", record.display()))?;
    let mut child = Command::new(&launch.program)
        .args(&launch.arguments)
        .args(std::env::args_os().skip(1))
        .stdin(if prompt.is_some() {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        .stderr(Stdio::inherit())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{program} could not be started: {error}"))?;
    let feeding = prompt
        .zip(child.stdin.take())
        .map(|(prompt, mut to_child)| {
            // Written beside the output's copying, so a target that answers before
            // it has read its whole input never waits on this.
            std::thread::spawn(move || to_child.write_all(&prompt))
        });
    // llmlint: ignore[changed_behavior_has_e2e] See suppressions.toml.
    let mut from_child = child
        .stdout
        .take()
        .ok_or_else(|| format!("{program} was started with no output to read"))?;
    let mut to_caller = std::io::stdout();
    let mut piece = [0_u8; 8192];
    loop {
        let count = from_child
            .read(&mut piece)
            // llmlint: ignore[changed_behavior_has_e2e] See suppressions.toml.
            .map_err(|error| format!("{program}'s output could not be read: {error}"))?;
        let Some(read) = piece.get(..count).filter(|read| !read.is_empty()) else {
            break;
        };
        to_caller
            .write_all(read)
            .and_then(|()| to_caller.flush())
            // llmlint: ignore[changed_behavior_has_e2e] See suppressions.toml.
            .map_err(|error| format!("the output could not be passed on: {error}"))?;
        kept.write_all(read)
            // llmlint: ignore[changed_behavior_has_e2e] See suppressions.toml.
            .map_err(|error| format!("{} could not be written: {error}", record.display()))?;
    }
    let status = child
        .wait()
        // llmlint: ignore[changed_behavior_has_e2e] See suppressions.toml.
        .map_err(|error| format!("{program} could not be waited for: {error}"))?;
    // A target that exits without reading its input leaves the write refused,
    // which is the target's own answer rather than this launch's failure.
    if let Some(feeding) = feeding {
        let _ = feeding.join();
    }
    Ok(status
        .code()
        .and_then(|code| u8::try_from(code).ok())
        .map_or(ExitCode::FAILURE, ExitCode::from))
}

fn launched() -> Result<ExitCode, String> {
    let launch = launch()?;
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().map(String::as_str) == Some(STATUS_COMMAND) {
        return passed_through(&launch);
    }
    let prompt = text_prompt(&arguments)?;
    let checking = prompt.as_deref().is_some_and(|prompt| {
        String::from_utf8_lossy(prompt).trim() == printobserver_server::readiness::check_prompt()
    });
    let (started, exited) = if arguments.iter().any(|argument| argument == COMPACT_PROMPT) {
        (Report::CompactionStarted, Report::CompactionExited)
    } else if checking {
        (Report::CheckStarted, Report::CheckExited)
    } else {
        (Report::Started, Report::Exited)
    };
    let record = tell(launch.control, started)?;
    let status = run(&launch, Path::new(record.trim()), prompt)?;
    tell(launch.control, exited)?;
    Ok(status)
}

/// Leave why this launch failed beside it: a harness's error stream goes to the
/// engine, which drops it, and the replay reads this to say what went wrong.
fn keep_the_reason(why: &str) {
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(program.with_file_name(LOG_FILE))
    {
        let _ = writeln!(log, "{why}");
    }
}

fn main() -> ExitCode {
    launched().unwrap_or_else(|why| {
        eprintln!("printobserver-server-turn-launcher: {why}");
        keep_the_reason(&why);
        ExitCode::FAILURE
    })
}
