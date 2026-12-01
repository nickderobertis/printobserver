//! The real-print replay's pass-through in front of the harness, as a process.
//!
//! It is installed beside a `launch.json` naming what to start and whom to tell,
//! so each journey copies it into a directory of its own. What it starts is the
//! published responder, and what it tells is a real socket here.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;

use printobserver_types::serde_json::json;
use tempfile::TempDir;

/// A control endpoint answering `/started` with where to keep the output, and
/// handing each path it was told over the channel, in order.
fn control(record: &Path) -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("its address").to_string();
    let record = record.display().to_string();
    let (told, heard) = mpsc::channel();
    std::thread::spawn(move || {
        for connection in listener.incoming() {
            let mut connection = connection.expect("a connection");
            let mut request = [0_u8; 1024];
            let read = connection.read(&mut request).expect("a request");
            let text = String::from_utf8_lossy(&request[..read]).into_owned();
            let path = text.split_whitespace().nth(1).unwrap_or("").to_owned();
            let body =
                if ["/started", "/compaction-started", "/check-started"].contains(&path.as_str()) {
                    record.clone()
                } else {
                    String::new()
                };
            connection
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .expect("an answer");
            told.send(path).expect("a reader");
        }
    });
    (address, heard)
}

/// The launcher, copied where it reads its launch file from, and that file.
fn installed(directory: &Path, control: &str, program: &Path) -> PathBuf {
    let launcher = directory.join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(
        env!("CARGO_BIN_EXE_printobserver-server-turn-launcher"),
        &launcher,
    )
    .expect("the launcher copies");
    std::fs::write(
        directory.join("launch.json"),
        json!({ "control": control, "program": program }).to_string(),
    )
    .expect("the launch file writes");
    launcher
}

/// Run `start` until the kernel no longer reports the program it starts busy.
///
/// A program copied a moment ago can still be held open for writing by a
/// child another test forked while the copy was being written, until that
/// child execs; the kernel refuses to run it meanwhile. That refusal is the
/// race, not the launcher, so it is waited out, for two seconds at most.
fn when_not_busy<T>(mut start: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match start() {
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            done => return done,
        }
    }
}

/// Run the launcher with one argument, the published responder scripted by `env`.
fn launched(launcher: &Path, env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(launcher);
    command.arg("--a-harness-argument").stdin(Stdio::null());
    for (name, value) in env {
        command.env(name, value);
    }
    when_not_busy(|| command.output()).expect("the launcher starts")
}

fn responder() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_printobserver-server-responder"))
}

/// What the harness prints reaches the caller and the record unchanged, its exit
/// is the launcher's, and the exit is reported before the launcher itself exits.
#[test]
fn the_harness_runs_exactly_as_it_was_asked_and_its_output_is_kept() {
    let scratch = TempDir::new().expect("a directory");
    let record = scratch.path().join("record");
    let (address, heard) = control(&record);
    let launcher = installed(scratch.path(), &address, &responder());
    let argv = scratch.path().join("argv");
    let answer = "{\"result\":\"an answer\"}";
    let output = launched(
        &launcher,
        &[
            ("MOCK_STDOUT", answer),
            ("MOCK_EXIT", "3"),
            ("MOCK_ARGV_FILE", argv.to_str().expect("a text path")),
            ("MOCK_PRESERVE_STDOUT", "1"),
        ],
    );
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "{said}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), answer);
    assert_eq!(std::fs::read_to_string(&record).expect("kept"), answer);
    let handed = std::fs::read_to_string(&argv).expect("the responder wrote its arguments");
    assert!(handed.contains("--a-harness-argument"), "{handed}");
    assert_eq!(heard.recv().expect("a report"), "/started");
    assert_eq!(heard.recv().expect("a report"), "/exited");
}

/// A harness started to compact a session is reported as a compaction, on its
/// own two paths, so the replay moves to the next event at a turn's exit alone;
/// its output still reaches the caller and the record.
#[test]
fn a_compaction_is_reported_as_one_and_its_output_is_kept() {
    let scratch = TempDir::new().expect("a directory");
    let record = scratch.path().join("record");
    let (address, heard) = control(&record);
    let launcher = installed(scratch.path(), &address, &responder());
    let answer = "{\"type\":\"result\",\"result\":\"\"}";
    let mut command = Command::new(&launcher);
    command
        .args(["-p", "/compact", "--resume", "SID"])
        .stdin(Stdio::null())
        .env("MOCK_STDOUT", answer)
        .env("MOCK_PRESERVE_STDOUT", "1");
    let output = when_not_busy(|| command.output()).expect("the launcher starts");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), answer);
    assert_eq!(std::fs::read_to_string(&record).expect("kept"), answer);
    assert_eq!(heard.recv().expect("a report"), "/compaction-started");
    assert_eq!(heard.recv().expect("a report"), "/compaction-exited");
}

/// The launcher with `arguments`, its prompt fed on its input and closed, as the
/// engine hands a run its prompt under `--input-format text`, and the input the
/// responder says it was handed.
fn prompted(launcher: &Path, arguments: &[&str], prompt: &str) -> (Output, String) {
    let input = launcher.with_file_name("input.json");
    let mut child = when_not_busy(|| {
        Command::new(launcher)
            .args(arguments)
            .env("PRINTOBSERVER_RESPONDER_SEEN", &input)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    })
    .expect("the launcher starts");
    child
        .stdin
        .take()
        .expect("its input")
        .write_all(prompt.as_bytes())
        .expect("it reads");
    let output = child.wait_with_output().expect("it ends");
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    let seen: printobserver_types::serde_json::Value = printobserver_types::serde_json::from_str(
        &std::fs::read_to_string(&input).unwrap_or_else(|_| panic!("the responder ran: {said}")),
    )
    .expect("the responder's record");
    let handed = seen["stdin"].as_str().expect("its input").to_owned();
    (output, handed)
}

/// The server's readiness check turn, the one `printobserver check-harness`
/// asks for, is reported on its own two paths rather than as a supervision
/// turn, and its prompt still reaches the harness byte for byte.
#[test]
fn a_readiness_check_is_reported_as_one_and_its_prompt_is_handed_on() {
    let scratch = TempDir::new().expect("a directory");
    let record = scratch.path().join("record");
    let (address, heard) = control(&record);
    let launcher = installed(scratch.path(), &address, &responder());
    let prompt = printobserver_server::readiness::check_prompt();
    let (output, handed) = prompted(&launcher, &["-p", "--input-format", "text"], &prompt);
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    assert_eq!(handed, prompt);
    assert!(record.exists(), "the check's output is kept");
    assert_eq!(heard.recv().expect("a report"), "/check-started");
    assert_eq!(heard.recv().expect("a report"), "/check-exited");
}

/// A turn handed any other prompt on its input is a supervision turn, however
/// the prompt arrives, and its prompt reaches the harness unchanged.
#[test]
fn a_turn_prompted_on_its_input_is_reported_as_a_turn() {
    let scratch = TempDir::new().expect("a directory");
    let record = scratch.path().join("record");
    let (address, heard) = control(&record);
    let launcher = installed(scratch.path(), &address, &responder());
    let prompt = "printobserver context --print-id P: caf\u{e9}, is the print right?";
    let (output, handed) = prompted(&launcher, &["-p", "--input-format", "text"], prompt);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(handed, prompt);
    assert_eq!(heard.recv().expect("a report"), "/started");
    assert_eq!(heard.recv().expect("a report"), "/exited");
}

/// The harness's own sign-in status command, which a check runs before its
/// turn, is no run: it passes straight through with its exit, reports nothing
/// and keeps no record.
#[test]
fn a_status_command_is_passed_through_and_reported_nowhere() {
    let scratch = TempDir::new().expect("a directory");
    let record = scratch.path().join("record");
    let (address, heard) = control(&record);
    let launcher = installed(scratch.path(), &address, &responder());
    let mut command = Command::new(&launcher);
    command
        .args(["auth", "status", "--json"])
        .stdin(Stdio::null())
        .env("MOCK_STDOUT", "{\"loggedIn\": true}")
        .env("MOCK_EXIT", "4");
    let output = when_not_busy(|| command.output()).expect("the launcher starts");
    assert_eq!(
        output.status.code(),
        Some(4),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "{\"loggedIn\": true}"
    );
    assert!(!record.exists());
    assert!(
        heard
            .recv_timeout(std::time::Duration::from_millis(500))
            .is_err(),
        "a status command reported to the replay"
    );
}

/// The harness's input and error streams are the caller's, and its output arrives
/// whatever its bytes.
#[test]
fn the_harness_has_the_callers_streams_and_its_bytes_arrive_unchanged() {
    let scratch = TempDir::new().expect("a directory");
    let record = scratch.path().join("record");
    let (address, _heard) = control(&record);
    let launcher = installed(scratch.path(), &address, &responder());
    let mut child = when_not_busy(|| {
        Command::new(&launcher)
            .env("MOCK_ECHO_STDIN", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
    })
    .expect("the launcher starts");
    let fed = "caf\u{e9} \u{2603}\n\tno trailing line";
    child
        .stdin
        .take()
        .expect("its input")
        .write_all(fed.as_bytes())
        .expect("it reads");
    let output = child.wait_with_output().expect("it ends");
    assert_eq!(String::from_utf8_lossy(&output.stdout), fed);
    assert_eq!(std::fs::read_to_string(&record).expect("kept"), fed);

    let said = launched(
        &launcher,
        &[("MOCK_STDERR", "said to the caller"), ("MOCK_STDOUT", "{}")],
    );
    assert!(String::from_utf8_lossy(&said.stderr).contains("said to the caller"));
}

/// A record that cannot be kept starts nothing, and says so.
#[test]
fn an_unwritable_record_starts_nothing() {
    let scratch = TempDir::new().expect("a directory");
    let record = scratch.path().join("no-such-directory").join("record");
    let (address, heard) = control(&record);
    let launcher = installed(scratch.path(), &address, &responder());
    let marker = scratch.path().join("started");
    let output = launched(
        &launcher,
        &[("MOCK_ARGV_FILE", marker.to_str().expect("a text path"))],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("could not be created"));
    assert!(!marker.exists(), "the harness must not have started");
    assert_eq!(heard.recv().expect("a report"), "/started");
}

/// With no launch file nothing is started, and the failure says why.
#[test]
fn a_launcher_with_no_launch_file_says_so() {
    let scratch = TempDir::new().expect("a directory");
    let launcher = scratch
        .path()
        .join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(
        env!("CARGO_BIN_EXE_printobserver-server-turn-launcher"),
        &launcher,
    )
    .expect("the launcher copies");
    let output = launched(&launcher, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("launch.json is unreadable"));
}

/// A launch file that names no program, or a target that cannot start, fails with
/// the reason rather than passing for a harness that answered nothing.
#[test]
fn a_target_that_cannot_start_is_a_failure_naming_it() {
    let scratch = TempDir::new().expect("a directory");
    let record = scratch.path().join("record");
    let (address, _heard) = control(&record);
    let missing = scratch.path().join("no-such-program");
    let launcher = installed(scratch.path(), &address, &missing);
    let output = launched(&launcher, &[]);
    assert_eq!(output.status.code(), Some(1));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("could not be started"), "{said}");

    std::fs::write(
        scratch.path().join("launch.json"),
        json!({ "control": address, "program": "x", "target": 3 }).to_string(),
    )
    .expect("the launch file writes");
    let output = launched(&launcher, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("is no launch file"));
}

/// A control endpoint answering anything but success is refused by name.
#[test]
fn a_refused_report_is_a_failure() {
    let scratch = TempDir::new().expect("a directory");
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("its address").to_string();
    std::thread::spawn(move || {
        let (mut connection, _) = listener.accept().expect("a connection");
        let mut request = [0_u8; 1024];
        let _ = connection.read(&mut request);
        let _ = connection.write_all(b"HTTP/1.1 500 No\r\nContent-Length: 0\r\n\r\n");
    });
    let launcher = installed(scratch.path(), &address, &responder());
    let output = launched(&launcher, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("refused /started"));
    let kept = std::fs::read_to_string(scratch.path().join("launcher.log")).expect("kept");
    assert!(kept.contains("refused /started"), "{kept}");
}

/// A control endpoint closing before a whole response is a failure naming that.
#[test]
fn a_report_with_no_whole_answer_is_a_failure() {
    let scratch = TempDir::new().expect("a directory");
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("its address").to_string();
    std::thread::spawn(move || {
        let (mut connection, _) = listener.accept().expect("a connection");
        let mut request = [0_u8; 1024];
        let _ = connection.read(&mut request);
        let _ = connection.write_all(b"HTTP/1.1 200 OK");
    });
    let launcher = installed(scratch.path(), &address, &responder());
    let output = launched(&launcher, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no whole response"));
}

/// A body shorter than its declared length is no record path to write to.
#[test]
fn a_report_answer_short_of_its_length_is_a_failure() {
    let scratch = TempDir::new().expect("a directory");
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
    let address = listener.local_addr().expect("its address").to_string();
    std::thread::spawn(move || {
        let (mut connection, _) = listener.accept().expect("a connection");
        let mut request = [0_u8; 1024];
        let _ = connection.read(&mut request);
        let _ = connection.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 90\r\n\r\npart");
    });
    let launcher = installed(scratch.path(), &address, &responder());
    let output = launched(&launcher, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no whole response"));
    assert!(!scratch.path().join("part").exists());
}

/// A control address nothing answers at stops the run before it starts anything.
#[test]
fn a_control_address_nothing_answers_at_starts_nothing() {
    let scratch = TempDir::new().expect("a directory");
    let closed = TcpListener::bind("127.0.0.1:0")
        .expect("a loopback port")
        .local_addr()
        .expect("its address")
        .to_string();
    let launcher = installed(scratch.path(), &closed, &responder());
    let output = launched(&launcher, &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("did not answer"));
}
