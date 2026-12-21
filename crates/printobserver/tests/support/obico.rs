//! A real loopback host standing in for `Obico`'s REST API, holding one live
//! printer and one archived one.
//!
//! The live printer is the record a real self-hosted `Obico` answered for
//! `GET /api/v1/printers/1/`, as the server's own journeys serve it
//! (`printobserver-server/tests/support/obico-printer.json`, whose
//! `provenance` says where it came from). The archived one is the same record
//! under another `id` and `name` with an `archived_at`, and is synthetic. The
//! host answers `GET /api/v1/printers/` with both, as `Obico` lists a token's
//! printers archived ones included, so what leaves the archived one out is
//! the server rather than the host; it answers the live printer's record, and
//! every other path `404`, the archived printer's record among them. It
//! answers only a request carrying `Authorization: Bearer <access_token>` and
//! refuses any other `403`, as `Obico` does, and it writes down the request
//! line of every request it is sent.

use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use printobserver_types::serde_json::{self, Value, json};

/// The recording the live printer's record is the `answer` of.
const RECORDED_PRINTER: &str =
    include_str!("../../../printobserver-server/tests/support/obico-printer.json");

/// The live printer: the recorded one.
pub const LIVE_PRINTER_ID: i64 = 1;

/// The archived printer beside it.
pub const ARCHIVED_PRINTER_ID: i64 = 2;

/// What the host holds between requests.
#[derive(Debug)]
struct Held {
    /// The token it admits.
    token: String,
    /// The live printer's record.
    live: Value,
    /// The archived printer's record.
    archived: Value,
    /// The request line of every request it was sent, in order.
    received: Mutex<Vec<String>>,
    /// Set when the host is dropped, so its thread stops accepting.
    stopping: AtomicBool,
}

/// `Obico`'s REST API, for as long as it is held.
#[derive(Debug)]
pub struct Obico {
    /// Where it is listening.
    address: SocketAddr,
    /// What it holds and what it was sent.
    held: Arc<Held>,
}

impl Obico {
    /// Start one admitting `token`.
    pub fn admitting(token: &str) -> Self {
        let recording: Value =
            serde_json::from_str(RECORDED_PRINTER).expect("the recording is JSON");
        let live = recording["answer"].clone();
        assert_eq!(live["id"], json!(LIVE_PRINTER_ID), "the recorded printer");
        let mut archived = live.clone();
        archived["id"] = json!(ARCHIVED_PRINTER_ID);
        archived["name"] = json!("retired bench printer");
        archived["archived_at"] = json!("2026-11-02T09:14:00.000000Z");
        archived["current_print"] = Value::Null;
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let address = listener.local_addr().expect("the bound address");
        let held = Arc::new(Held {
            token: token.to_owned(),
            live,
            archived,
            received: Mutex::new(Vec::new()),
            stopping: AtomicBool::new(false),
        });
        let serving = Arc::clone(&held);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if serving.stopping.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(stream) = stream {
                    respond(stream, &serving);
                }
            }
        });
        Self { address, held }
    }

    /// Its address, as the configuration names it.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The request line of every request it was sent, in order.
    pub fn received(&self) -> Vec<String> {
        self.held
            .received
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Obico {
    fn drop(&mut self) {
        self.held.stopping.store(true, Ordering::SeqCst);
        // Wake the accepting thread so it sees the flag and stops.
        let _ = TcpStream::connect(self.address);
    }
}

/// Read one request's head, keep its line, and answer it.
fn respond(mut stream: TcpStream, held: &Held) {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
        }
    }
    let text = String::from_utf8_lossy(&request).into_owned();
    let mut lines = text.split("\r\n");
    let line = lines.next().unwrap_or_default().to_owned();
    let bearer = format!("authorization: bearer {}", held.token);
    let admitted = lines.any(|header| header.eq_ignore_ascii_case(&bearer));
    held.received
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(line.clone());
    let reads_the_record = format!("GET /api/v1/printers/{LIVE_PRINTER_ID}/ ");
    let (status, body) = if !admitted {
        (
            "403 Forbidden",
            json!({ "detail": "Authentication credentials were not provided." }),
        )
    } else if line.starts_with("GET /api/v1/printers/ ") {
        ("200 OK", json!([held.live, held.archived]))
    } else if line.starts_with(&reads_the_record) {
        ("200 OK", held.live.clone())
    } else {
        ("404 Not Found", json!({ "detail": "Not found." }))
    };
    let body = body.to_string();
    let answering = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(answering.as_bytes());
    let _ = stream.flush();
}
