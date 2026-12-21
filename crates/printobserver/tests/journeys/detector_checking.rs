//! `printobserver check-detector` against a freshly started supervisor that
//! has `Obico` configured and has to find which of its printers to read.
//!
//! The supervisor is started here rather than taken from a world, because a
//! world's store already holds a print: this one starts over an empty state
//! directory, its machine idle, its `[obico]` table naming the API's address
//! and token and no `printer_id`, and no webhook posted to it. `Obico`'s API is
//! the loopback host of `support/obico.rs`, holding one live printer and one
//! archived one, and it writes down every request it is sent — so the journey
//! says which reads the one answer rested on, and in what order.

use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::Ordering;

use printobserver_types::serde_json::{Value, json};
use tempfile::TempDir;

use crate::machine::{Machine, Reports};
use crate::obico::{LIVE_PRINTER_ID, Obico};
use crate::world::{CREDENTIAL, Printer, committed_skill, server_value, supervising, toml_of};

/// The token the supervisor reads `Obico`'s API with.
const OBICO_TOKEN: &str = "an-obico-access-token-for-this-journey";

/// A supervisor started for this journey, stopped when it is dropped.
struct Supervisor {
    /// Its own root: state directory, configuration and client configuration.
    root: TempDir,
    /// The machine on the far side of its printer port.
    machine: Machine,
    /// The process.
    server: Child,
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl Supervisor {
    /// Start one over an empty state directory and an idle machine, reading
    /// `obico`'s API with no printer named.
    fn reading(obico: &Obico) -> Self {
        let root = TempDir::new().expect("this journey's own root");
        let state = root.path().join("state");
        std::fs::create_dir_all(&state).expect("a state directory");
        let machine = Machine::start();
        machine.reports(Reports::Operational);
        let printer = Printer::StoodIn(machine.clone());
        let mut document = server_value(&state, &printer, &committed_skill());
        document["obico"] = json!({ "url": obico.url(), "access_token": OBICO_TOKEN });
        let configuration = root.path().join("server.toml");
        std::fs::write(&configuration, toml_of(&document)).expect("the configuration is writable");
        let no_harness = root.path().join("no-harness-on-this-path");
        std::fs::create_dir_all(&no_harness).expect("an empty directory to search");
        let (server, address, _said) = supervising(&configuration, no_harness.as_os_str());
        std::fs::write(
            root.path().join("client.toml"),
            format!("[client]\nserver = \"http://{address}\"\ncredential = \"{CREDENTIAL}\"\n"),
        )
        .expect("the client configuration is writable");
        Self {
            root,
            machine,
            server,
        }
    }

    /// Run one client command as the operator, and read the document it
    /// printed.
    fn run(&self, arguments: &[&str]) -> Value {
        run_against(&self.root.path().join("client.toml"), arguments)
    }
}

/// Run `printobserver <arguments> --json` under `client`, held to having
/// succeeded and to having printed one document.
fn run_against(client: &Path, arguments: &[&str]) -> Value {
    let ran = Command::new(env!("CARGO_BIN_EXE_printobserver"))
        .args(arguments)
        .args(["--json", "--config"])
        .arg(client)
        .output()
        .expect("the command runs");
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    assert!(ran.status.success(), "{arguments:?} failed: {printed}");
    printobserver_types::serde_json::from_slice(&ran.stdout)
        .unwrap_or_else(|_| panic!("{arguments:?} printed no document: {printed}"))
}

/// The first check a freshly started supervisor is asked, with nothing naming
/// a printer, finds the one live printer `Obico` lists and reads its record
/// for that answer: ready, that printer, `found`. The host received the list
/// and then that record, and nothing else; the machine was commanded nothing
/// and no print record was opened.
pub fn a_fresh_server_finds_the_only_live_printer_and_answers_ready() {
    let obico = Obico::admitting(OBICO_TOKEN);
    let supervisor = Supervisor::reading(&obico);
    assert_eq!(
        obico.received(),
        Vec::<String>::new(),
        "the supervisor read Obico before it was asked to"
    );

    let answer = supervisor.run(&["check-detector"]);
    assert_eq!(
        answer,
        json!({
            "ready": true,
            "printer_id": LIVE_PRINTER_ID,
            "printer_source": "found",
            "reason": null,
            "next_step": null,
        })
    );
    assert_eq!(
        obico.received(),
        vec![
            "GET /api/v1/printers/ HTTP/1.1".to_owned(),
            format!("GET /api/v1/printers/{LIVE_PRINTER_ID}/ HTTP/1.1"),
        ],
        "the answer did not rest on the search and a read of the found record"
    );
    assert_eq!(
        supervisor.machine.commanded.load(Ordering::SeqCst),
        0,
        "the check sent the machine a command"
    );
    let prints = supervisor.run(&["prints"]);
    assert_eq!(prints["prints"], json!([]), "a print was opened: {prints}");
}
