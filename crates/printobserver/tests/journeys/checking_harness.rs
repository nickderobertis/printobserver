//! `printobserver check-harness` against a running supervisor, with the
//! harness program stood in for at its process boundary.
//!
//! The stand-in is a shell script put on the supervisor's own path under the
//! harness's own program name, which is why this is Unix alone. It replaces
//! the provider's program and only that: the supervisor runs its status command
//! and the check's turn exactly as it would run the real program — the turn
//! through `OneHarness`, which builds the arguments and reads the reply — and
//! the script writes down what it was run with. What it does is read, on each
//! run, from a control directory a journey writes, so one supervisor is asked
//! the same check under several harness behaviours.
//!
//! Every journey here runs the supervisor and the command with a decoy value
//! of the variable the adapter's table declares for the harness, as an
//! operator's own shell and a service's unit may carry one: the stand-in
//! records the value it was actually run with, which has to be the sign-in
//! directory under the supervisor's configured state directory.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use printobserver_server::{HarnessSignIn, SIGN_INS};
use printobserver_types::serde_json::{Value, json};
use tempfile::TempDir;

use crate::proxy::Proxy;
use crate::world::{CREDENTIAL, OTHER_CREDENTIAL, Printer, STOOD_IN, World, committed_skill};

/// What the stand-in's directory is called beside its control files.
const BIN: &str = "harness-bin";

/// The file every run of the stand-in appends one line to.
const RECORDS: &str = "records";

/// The control file deciding what the stand-in's status command answers.
const STATUS_MODE: &str = "status";

/// The control file deciding what the stand-in's turn does.
const TURN_MODE: &str = "turn";

/// The file a harness keeps its sign-in's own secret in, which the marker
/// journey plants.
const CREDENTIALS_FILE: &str = ".credentials.json";

/// A string that appears nowhere but in the planted credentials file.
const MARKER: &str = "pobs-cred-marker-7c41d9e2b8f06a35";

/// A decoy sign-in directory, which the supervisor and the command are both
/// run with in their own environments, and which nothing may use.
const DECOY: &str = "/nonexistent/an-operators-own-sign-in";

/// The session every stand-in reply names.
const SESSION: &str = "0198a000-0000-7000-8000-0000000000c4";

/// The bound a journey shortens the check's turn to, in seconds.
const SHORT_TIMEOUT_S: u64 = 2;

/// A stand-in for one harness, in a directory of its own, with the files that
/// steer it and the file it records into.
struct StandIn {
    /// The directory holding the stand-in, its control files and its records.
    root: TempDir,
    /// The harness it stands in for.
    entry: &'static HarnessSignIn,
}

impl StandIn {
    /// A stand-in for the harness of `identity`, whose status command answers
    /// `status` and whose turn does `turn`.
    fn new(identity: &str, status: &str, turn: &str) -> Self {
        let entry = SIGN_INS
            .iter()
            .find(|entry| entry.identity() == identity)
            .unwrap_or_else(|| panic!("`{identity}` is not in the adapter's table"));
        let root = TempDir::new().expect("a directory for the stand-in");
        let stand_in = Self { root, entry };
        stand_in.steer(status, turn);
        let script = stand_in.script();
        let _held = crate::harness::forking();
        let bin = stand_in.root.path().join(BIN);
        std::fs::create_dir_all(&bin).expect("a directory for the program");
        let path = bin.join(entry.program());
        std::fs::write(&path, script).expect("the stand-in is writable");
        let mut mode = std::fs::metadata(&path)
            .expect("the stand-in is there")
            .permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut mode, 0o755);
        std::fs::set_permissions(&path, mode).expect("the stand-in is executable");
        stand_in
    }

    /// Steer what the next runs do.
    fn steer(&self, status: &str, turn: &str) {
        std::fs::write(self.root.path().join(STATUS_MODE), status).expect("a control file");
        std::fs::write(self.root.path().join(TURN_MODE), turn).expect("a control file");
    }

    /// The search path the supervisor runs with: the stand-in first, then the
    /// system directories its own shell commands are in.
    fn search_path(&self) -> PathBuf {
        PathBuf::from(format!(
            "{}:/usr/bin:/bin",
            self.root.path().join(BIN).display()
        ))
    }

    /// Every line the stand-in has recorded, in order.
    fn records(&self) -> Vec<String> {
        std::fs::read_to_string(self.root.path().join(RECORDS))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Forget what it has recorded.
    fn forget(&self) {
        let _ = std::fs::remove_file(self.root.path().join(RECORDS));
    }

    /// What the turn flag is and what a reply is, in this harness's own
    /// dialect: Claude Code's result document after `-p`, or Codex's JSON event
    /// stream after `exec` — an answer carrying the expected words and one
    /// that does not, each quoted for the shell.
    fn dialect(&self) -> (&'static str, String, String) {
        let quoted = |text: String| {
            assert!(!text.contains('\''), "a stand-in's answer carries a quote");
            format!("'{text}'")
        };
        let claude = |result: &str| {
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": result,
                "session_id": SESSION,
            })
            .to_string()
        };
        let codex = |text: &str| {
            [
                json!({ "type": "thread.started", "thread_id": SESSION }),
                json!({ "type": "turn.started" }),
                json!({
                    "type": "item.completed",
                    "item": { "id": "item_0", "type": "agent_message", "text": text },
                }),
                json!({
                    "type": "turn.completed",
                    "usage": { "input_tokens": 12, "cached_input_tokens": 0, "output_tokens": 4 },
                }),
            ]
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
        };
        let (flag, reply): (&str, &dyn Fn(&str) -> String) = if self.entry.identity() == "codex" {
            ("exec", &codex)
        } else {
            ("-p", &claude)
        };
        (
            flag,
            quoted(reply("printobserver harness ready")),
            quoted(reply("Hello! What would you like me to look at?")),
        )
    }

    /// The script. Each mode the control files can name is one way a harness
    /// behaves.
    fn script(&self) -> String {
        let variable = self.entry.config_env();
        let root = self.root.path().display();
        let session = SESSION;
        let (turn_flag, answer, wrong) = self.dialect();
        format!(
            r#"#!/bin/sh
dir="${{{variable}:-}}"
records="{root}/{RECORDS}"
secret=$(sed -n 's/.*"accessToken":"\([^"]*\)".*/\1/p' "$dir/{CREDENTIALS_FILE}" 2>/dev/null)
case "$1" in
    --version)
        echo "0.0.0 (a stand-in)"
        exit 0
        ;;
    auth)
        echo "status {variable}=$dir args=$*" >> "$records"
        cat "$dir/{CREDENTIALS_FILE}" >&2 2>/dev/null
        case "$(cat "{root}/{STATUS_MODE}")" in
            in)
                printf '{{"loggedIn": true, "authMethod": "claude.ai", "account": "%s"}}\n' "$secret"
                exit 0
                ;;
            out)
                printf '{{"loggedIn": false, "authMethod": "none", "account": "%s"}}\n' "$secret"
                exit 1
                ;;
            silent)
                echo "pids $$" >> "$records"
                exec sleep 300
                ;;
        esac
        exit 2
        ;;
    {turn_flag})
        echo "turn {variable}=$dir" >> "$records"
        cat "$dir/{CREDENTIALS_FILE}" >&2 2>/dev/null
        case "$(cat "{root}/{TURN_MODE}")" in
            answer)
                cat > /dev/null
                printf '%s\n' {answer}
                exit 0
                ;;
            wrong)
                cat > /dev/null
                printf '%s\n' {wrong}
                exit 0
                ;;
            auth)
                cat > /dev/null
                printf '{{"type":"result","subtype":"success","is_error":true,"api_error_status":401,"result":"Invalid API key %s · Please run /login","session_id":"{session}"}}\n' "$secret"
                exit 1
                ;;
            silent)
                cat > /dev/null &
                echo "pids $$ $!" >> "$records"
                exec sleep 300
                ;;
        esac
        exit 2
        ;;
esac
echo "unexpected $*" >> "$records"
exit 2
"#
        )
    }
}

/// A supervisor over a stood-in machine, running with `stand_in` first on its
/// path and the decoy sign-in variable in its environment, its configuration
/// as `edit` leaves it.
fn supervised_by(stand_in: &StandIn, edit: impl FnOnce(&mut Value)) -> World {
    let mut world = World::configured(
        STOOD_IN,
        &committed_skill(),
        Some(&stand_in.search_path()),
        edit,
    );
    // Started again under the decoy: the world starts its supervisor with the
    // path alone, and a service's unit may carry the variable as well as an
    // operator's shell may.
    let _ = world.server.kill();
    let _ = world.server.wait();
    let mut server = Command::new(env!("CARGO_BIN_EXE_printobserver"))
        .arg("server")
        .arg("--config")
        .arg(world.root.path().join("server.toml"))
        .env("PATH", stand_in.search_path())
        .env(stand_in.entry.config_env(), DECOY)
        .stderr(Stdio::piped())
        .spawn()
        .expect("the command that runs the supervisor runs");
    let (address, said) = crate::announced::serving(&mut server, "the supervisor");
    world.server = server;
    world.proxy = Proxy::in_front_of(address);
    world.said = std::sync::Mutex::new(said);
    for (config, credential) in [
        (world.client_config(), CREDENTIAL),
        (world.other_client_config(), OTHER_CREDENTIAL),
    ] {
        std::fs::write(
            config,
            format!(
                "[client]\nserver = \"{}\"\ncredential = \"{credential}\"\n",
                world.proxy.url()
            ),
        )
        .expect("the client configuration is writable");
    }
    stand_in.forget();
    world
}

/// The sign-in directory the supervisor's configuration points the harness
/// at: `<state_dir>/harness/<identity>`.
fn sign_in_directory(world: &World, entry: &HarnessSignIn) -> PathBuf {
    let directory = entry.directory(&world.root.path().join("state"));
    directory.canonicalize().unwrap_or_else(|error| {
        panic!(
            "the supervisor prepared no sign-in directory at {}: {error}",
            directory.display()
        )
    })
}

/// What one run of the command printed, how it exited and how long it took.
struct Checked {
    /// The answer it printed.
    answer: Value,
    /// Everything it printed, both streams.
    printed: String,
    /// How long it took to return.
    took: Duration,
}

/// Run `printobserver check-harness` as the operator, with the decoy in its
/// own environment, and hold it to having succeeded and to having commanded
/// the machine nothing.
fn check(world: &World, stand_in: &StandIn) -> Checked {
    let commanded_before = commanded(world);
    let started = Instant::now();
    let ran = Command::new(env!("CARGO_BIN_EXE_printobserver"))
        .args(["check-harness", "--json", "--config"])
        .arg(world.client_config())
        .env(stand_in.entry.config_env(), DECOY)
        .output()
        .expect("the command runs");
    let took = started.elapsed();
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    assert!(ran.status.success(), "`check-harness` failed: {printed}");
    let answer = printobserver_types::serde_json::from_slice(&ran.stdout)
        .unwrap_or_else(|_| panic!("`check-harness` printed no document: {printed}"));
    assert_eq!(
        commanded(world),
        commanded_before,
        "the check sent the machine a command"
    );
    Checked {
        answer,
        printed,
        took,
    }
}

/// How many commands the stood-in machine has been sent.
fn commanded(world: &World) -> usize {
    match &world.printer {
        Printer::StoodIn(machine) => machine.commanded.load(Ordering::SeqCst),
        Printer::Scripted { .. } => panic!("these journeys run over a stood-in machine"),
    }
}

/// Every run the stand-in recorded named the sign-in directory under the
/// supervisor's state directory, and never the decoy; and the runs were the
/// ones `expected` names, in order.
fn ran_in_the_sign_in_directory(world: &World, stand_in: &StandIn, expected: &[&str]) {
    let directory = sign_in_directory(world, stand_in.entry);
    let variable = stand_in.entry.config_env();
    let records: Vec<String> = stand_in
        .records()
        .into_iter()
        .filter(|line| !line.starts_with("pids "))
        .collect();
    let kinds: Vec<&str> = records
        .iter()
        .map(|line| line.split_whitespace().next().unwrap_or_default())
        .collect();
    assert_eq!(
        kinds, expected,
        "the stand-in was run otherwise: {records:#?}"
    );
    for line in &records {
        let recorded = line
            .split_whitespace()
            .find_map(|word| word.strip_prefix(&format!("{variable}=")))
            .unwrap_or_else(|| panic!("the stand-in recorded no {variable}: {line}"));
        assert_ne!(
            recorded, DECOY,
            "the harness was run with the decoy: {line}"
        );
        let recorded = Path::new(recorded)
            .canonicalize()
            .unwrap_or_else(|error| panic!("{recorded} is no directory: {error}"));
        assert_eq!(
            recorded, directory,
            "the harness was run with another sign-in directory: {line}"
        );
    }
}

/// A signed-in harness that answers is ready, with neither a reason nor a
/// next step; its status command was run as Claude Code's own.
#[test]
fn a_signed_in_harness_that_answers_is_ready() {
    let stand_in = StandIn::new("claude-code", "in", "answer");
    let world = supervised_by(&stand_in, |_| {});

    let checked = check(&world, &stand_in);

    assert_eq!(
        checked.answer,
        json!({
            "ready": true,
            "harness": "claude-code",
            "signed_in": "yes",
            "turn": "answered",
            "reason": null,
            "next_step": null,
        })
    );
    ran_in_the_sign_in_directory(&world, &stand_in, &["status", "turn"]);
    assert!(
        stand_in.records()[0].ends_with("args=auth status --json"),
        "the status command was not Claude Code's own: {:?}",
        stand_in.records()
    );
}

/// A harness whose status says it is not signed in is not asked for a turn,
/// and the next step is the sign-in.
#[test]
fn a_harness_not_signed_in_is_told_to_sign_in_and_not_asked_for_a_turn() {
    let stand_in = StandIn::new("claude-code", "out", "answer");
    let world = supervised_by(&stand_in, |_| {});

    let checked = check(&world, &stand_in);

    assert_eq!(
        checked.answer,
        json!({
            "ready": false,
            "harness": "claude-code",
            "signed_in": "no",
            "turn": "not_tried",
            "reason": "The claude-code harness reports that it is not signed in for the user \
                       this server runs as, so no check turn was tried.",
            "next_step": "printobserver sign-in",
        })
    );
    ran_in_the_sign_in_directory(&world, &stand_in, &["status"]);
    assert_eq!(
        printobserver_server::SIGN_IN_COMMAND,
        format!("printobserver {}", printobserver::surface::SIGN_IN_COMMAND),
        "the next step names a command this program does not have"
    );
}

/// A status command that never answers is ended at the check's own bound and
/// says nothing either way: the sign-in is `unknown`, and the turn decides.
#[test]
fn a_status_command_that_never_answers_is_ended_and_the_turn_decides() {
    let stand_in = StandIn::new("claude-code", "silent", "answer");
    let world = supervised_by(&stand_in, |document| {
        document["supervisor"]["check_turn_timeout_s"] = json!(SHORT_TIMEOUT_S);
    });

    let checked = check(&world, &stand_in);

    assert_eq!(
        checked.answer,
        json!({
            "ready": true,
            "harness": "claude-code",
            "signed_in": "unknown",
            "turn": "answered",
            "reason": null,
            "next_step": null,
        })
    );
    assert!(
        checked.took >= Duration::from_secs(SHORT_TIMEOUT_S)
            && checked.took < Duration::from_secs(SHORT_TIMEOUT_S + 20),
        "the status command was not ended at the check's bound: {:?}",
        checked.took
    );
    ran_in_the_sign_in_directory(&world, &stand_in, &["status", "turn"]);
    no_process_left(&stand_in, 1);
}

/// A harness that says it is signed in and then fails its turn on an
/// authentication failure — a lapsed token — is not ready, and the next step
/// is the sign-in.
#[test]
fn a_signed_in_harness_whose_turn_is_refused_its_sign_in_is_told_to_sign_in() {
    let stand_in = StandIn::new("claude-code", "in", "auth");
    let world = supervised_by(&stand_in, |_| {});

    let checked = check(&world, &stand_in);

    assert_eq!(
        checked.answer,
        json!({
            "ready": false,
            "harness": "claude-code",
            "signed_in": "yes",
            "turn": "failed",
            "reason": "The claude-code harness's check turn failed with an authentication \
                       failure: the harness refused the sign-in this server's turns run under.",
            "next_step": "printobserver sign-in",
        })
    );
    ran_in_the_sign_in_directory(&world, &stand_in, &["status", "turn"]);
}

/// A harness with no status command this program knows is `unknown`, and is
/// ready exactly when its turn answers: never asked a status, and decided by
/// the turn alone, both ways.
#[test]
fn a_harness_with_no_known_status_command_is_ready_only_when_its_turn_answers() {
    let stand_in = StandIn::new("codex", "in", "answer");
    let world = supervised_by(&stand_in, |document| {
        document["supervisor"]["harness"] = json!("codex");
    });

    let answered = check(&world, &stand_in);
    ran_in_the_sign_in_directory(&world, &stand_in, &["turn"]);
    stand_in.forget();
    stand_in.steer("in", "wrong");
    let unanswered = check(&world, &stand_in);

    assert_eq!(
        answered.answer,
        json!({
            "ready": true,
            "harness": "codex",
            "signed_in": "unknown",
            "turn": "answered",
            "reason": null,
            "next_step": null,
        })
    );
    assert_eq!(
        unanswered.answer,
        json!({
            "ready": false,
            "harness": "codex",
            "signed_in": "unknown",
            "turn": "failed",
            "reason": "The codex harness replied to its check turn, but the reply did not carry \
                       the expected words \"printobserver harness ready\".",
            "next_step": "Run `printobserver check-harness` again, and if the reply still does \
                          not carry them, check the configured codex harness and the model it \
                          runs.",
        })
    );
    ran_in_the_sign_in_directory(&world, &stand_in, &["turn"]);
}

/// A harness that never replies is ended at the shortened timeout: the
/// command returns on its own, the stand-in and what it started are gone, and
/// the answer says the turn timed out, naming the bound, and what to check.
#[test]
fn a_harness_that_never_replies_is_ended_at_the_timeout_and_named_as_timed_out() {
    let stand_in = StandIn::new("claude-code", "in", "silent");
    let world = supervised_by(&stand_in, |document| {
        document["supervisor"]["check_turn_timeout_s"] = json!(SHORT_TIMEOUT_S);
    });

    let checked = check(&world, &stand_in);

    assert_eq!(
        checked.answer,
        json!({
            "ready": false,
            "harness": "claude-code",
            "signed_in": "yes",
            "turn": "failed",
            "reason": "The claude-code harness's check turn timed out: no reply came within 2 \
                       seconds.",
            "next_step": "Check that the claude-code harness can reach its service from this \
                          host, then run `printobserver check-harness` again.",
        })
    );
    assert!(
        checked.took >= Duration::from_secs(SHORT_TIMEOUT_S),
        "the check returned before its turn could have timed out: {:?}",
        checked.took
    );
    assert!(
        checked.took < Duration::from_secs(SHORT_TIMEOUT_S + 30),
        "the check did not return at its timeout: {:?}",
        checked.took
    );
    ran_in_the_sign_in_directory(&world, &stand_in, &["status", "turn"]);
    no_process_left(&stand_in, 2);
}

/// Every process the stand-in said it left waiting — `expected` of them — is
/// gone once the check has returned.
fn no_process_left(stand_in: &StandIn, expected: usize) {
    let started: BTreeSet<u32> = stand_in
        .records()
        .iter()
        .filter_map(|line| line.strip_prefix("pids "))
        .flat_map(|pids| {
            pids.split_whitespace()
                .map(|pid| pid.parse().expect("a pid"))
        })
        .collect();
    assert_eq!(
        started.len(),
        expected,
        "the stand-in recorded other processes than it was steered to start"
    );
    for pid in started {
        assert!(
            !running(pid),
            "harness process {pid} is still running after the check returned"
        );
    }
}

/// Whether a process is running: there, and not a zombie its parent has yet
/// to reap.
fn running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_none_or(|(_, rest)| !rest.starts_with('Z'))
    })
}

/// A harness that replies without the expected words is not ready, and the
/// answer says so, naming the command to run again and the harness to check.
#[test]
fn a_reply_without_the_expected_words_is_named_as_such() {
    let stand_in = StandIn::new("claude-code", "in", "wrong");
    let world = supervised_by(&stand_in, |_| {});

    let checked = check(&world, &stand_in);

    assert_eq!(
        checked.answer,
        json!({
            "ready": false,
            "harness": "claude-code",
            "signed_in": "yes",
            "turn": "failed",
            "reason": "The claude-code harness replied to its check turn, but the reply did not \
                       carry the expected words \"printobserver harness ready\".",
            "next_step": "Run `printobserver check-harness` again, and if the reply still does \
                          not carry them, check the configured claude-code harness and the model \
                          it runs.",
        })
    );
    ran_in_the_sign_in_directory(&world, &stand_in, &["status", "turn"]);
}

/// A credentials file planted in the sign-in directory, whose secret the
/// stand-in repeats in its status answer, on its error stream and in a refused
/// turn's reply, reaches none of the command's output, the supervisor's log,
/// the event log or any file under the state directory beside itself.
#[test]
fn a_planted_credential_reaches_nothing_the_check_answers_logs_or_records() {
    let stand_in = StandIn::new("claude-code", "in", "auth");
    let world = supervised_by(&stand_in, |_| {});
    let directory = sign_in_directory(&world, stand_in.entry);
    let planted = directory.join(CREDENTIALS_FILE);
    std::fs::write(
        &planted,
        format!(r#"{{"claudeAiOauth":{{"accessToken":"{MARKER}","refreshToken":"{MARKER}"}}}}"#),
    )
    .expect("the credentials file is writable");

    // Everything stored from here on is read back below, whichever print or
    // none it is about.
    let cursor = events_after(&world, None)["cursor"]
        .as_str()
        .expect("an events read answers its cursor")
        .to_owned();
    let refused = check(&world, &stand_in);
    stand_in.steer("out", "answer");
    let signed_out = check(&world, &stand_in);
    stand_in.steer("in", "answer");
    let answered = check(&world, &stand_in);

    assert_eq!(refused.answer["turn"], "failed", "{:#}", refused.answer);
    assert_eq!(
        signed_out.answer["signed_in"], "no",
        "{:#}",
        signed_out.answer
    );
    assert_eq!(answered.answer["ready"], true, "{:#}", answered.answer);
    for (what, printed) in [
        ("the refused check", &refused.printed),
        ("the signed-out check", &signed_out.printed),
        ("the answered check", &answered.printed),
    ] {
        assert!(
            !printed.contains(MARKER),
            "{what} printed the credential: {printed}"
        );
    }
    let said = world.said_so_far();
    assert!(
        !said.contains(MARKER),
        "the supervisor logged the credential: {said}"
    );
    let stored_since = events_after(&world, Some(&cursor));
    assert!(
        !stored_since.to_string().contains(MARKER),
        "the event log carries the credential: {stored_since:#}"
    );
    let planted = planted.canonicalize().expect("the planted file is there");
    for file in files_under(&world.root.path().join("state")) {
        if file.canonicalize().is_ok_and(|found| found == planted) {
            continue;
        }
        let bytes = std::fs::read(&file).unwrap_or_default();
        assert!(
            !bytes
                .windows(MARKER.len())
                .any(|window| window == MARKER.as_bytes()),
            "{} carries the credential",
            file.display()
        );
    }
}

/// The event log's events after `cursor` — after the newest stored, with
/// none — whatever print they are about, as the command answers them.
fn events_after(world: &World, cursor: Option<&str>) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_printobserver"));
    command.args(["events", "--json", "--wait-s", "0", "--limit"]);
    command.arg(printobserver_server::MAX_EVENTS_LIMIT.to_string());
    if let Some(cursor) = cursor {
        command.args(["--after", cursor]);
    }
    let read = command
        .arg("--config")
        .arg(world.client_config())
        .output()
        .expect("the event log is read");
    assert!(
        read.status.success(),
        "the event log could not be read: {}",
        String::from_utf8_lossy(&read.stdout)
    );
    printobserver_types::serde_json::from_slice(&read.stdout).expect("the event log is a document")
}

/// Every file under a directory, at any depth.
fn files_under(directory: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => pending.push(path),
                Ok(kind) if kind.is_file() => found.push(path),
                _ => {}
            }
        }
    }
    found
}
