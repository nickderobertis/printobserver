//! Real loopback hosts standing in for `Obico`'s REST API and for its
//! failure detector's `ml_api`.
//!
//! The REST host serves `GET /api/v1/printers/{id}/` from [`RECORDED_PRINTER`]
//! — the answer a real self-hosted `Obico`, brought up at revision
//! `49c0bc70` by `tools/obico-env`, gave that read under a bearer
//! `access_token` while it had a running print, recorded by
//! `tools/obico-env/obico_record.py`, with the printer's own
//! credential `auth_token` (which the answer carries twice, once on the
//! printer and once on its current print's printer) replaced by a sentinel.
//! A journey moves only the three fields the status reads between reads:
//! `current_print`, `pic` and `normalized_p`.
//! It serves `GET /api/v1/printers/` too — `Obico`'s list of the token's
//! printers, a bare array of the same records — listing the recorded printer
//! and any other a journey adds, archived ones included with their
//! `archived_at`, so what leaves an archived printer out is the server rather
//! than the host. A printer archived or held no longer answers its record
//! `404`, as `Obico`'s does.
//! It answers only a request carrying `Authorization: Bearer <access_token>`
//! and refuses any other `403`, as `Obico` does; it answers an
//! acknowledgement `200`, and anything else `404`. The `ml_api` host answers
//! its `/hc/` `200` or `503`. Both keep every request they received, with the
//! instant it arrived, so a journey can say what reached them and how often.
//!
//! In the style of the adapter's own image host: a real socket, so the client
//! under test is the server's own.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use printobserver_types::serde_json::{self, Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// The recording the REST host serves the `answer` of; its `provenance` says
/// where that answer came from.
pub const RECORDED_PRINTER: &str = include_str!("obico-printer.json");

/// The recorded answer, held to the identifiers the journeys name it by.
fn recorded() -> Value {
    let recording: Value = serde_json::from_str(RECORDED_PRINTER).expect("the recording is JSON");
    assert_eq!(
        recording["provenance"]["sentinel"],
        json!(AUTH_TOKEN_SENTINEL),
        "the sentinel the recording's credentials were replaced with"
    );
    let answer = recording["answer"].clone();
    assert_eq!(
        answer["id"],
        json!(RECORDED_PRINTER_ID),
        "the recorded printer"
    );
    assert_eq!(
        answer["auth_token"],
        json!(AUTH_TOKEN_SENTINEL),
        "the recording's credential is the sentinel"
    );
    answer
}

/// The printer the recorded answer is.
pub const RECORDED_PRINTER_ID: i64 = 1;

/// The print every journey's world has open, by `Obico`'s identifier for it:
/// the one the committed failure alert sample names.
pub const ACTIVE_PRINT: i64 = 4211;

/// The credential the recorded answer carries, which nothing the server
/// writes may carry.
pub const AUTH_TOKEN_SENTINEL: &str = "SENTINEL-obico-printer-auth-token-0b6f3c";

/// One request a host received: its method and path, its headers, and when.
#[derive(Debug, Clone)]
pub struct Request {
    /// The method and the path, as the request line names them.
    pub line: String,
    /// Its headers.
    pub headers: Vec<String>,
    /// When it arrived.
    pub at: Instant,
}

impl Request {
    /// Its path.
    pub fn path(&self) -> &str {
        self.line.split(' ').nth(1).unwrap_or_default()
    }
}

/// How the REST host answers a printer read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    /// With the record.
    Answering,
    /// With nothing, for longer than the server's read waits.
    Hanging,
    /// With the start of an answer, and then nothing more.
    BreakingOff,
    /// As [`Mood::BreakingOff`], a second after the read arrived: a read made
    /// in this mood fails once the host may already answer another way.
    BreakingOffLate,
    /// With `500`, as a server failing behind its own address does.
    Failing,
}

/// What one host holds between requests.
#[derive(Debug)]
struct Held {
    /// How it answers a printer read.
    mood: Mood,
    /// Whether it answers its one record at every printer's path, as a
    /// misrouted host would.
    any_printer: bool,
    /// The answer it serves.
    answer: Value,
    /// Whether it holds the recorded printer at all.
    holds_recorded: bool,
    /// The printers it holds beside the recorded one.
    others: Vec<Value>,
    /// What it answers its list with instead of the printers it holds, when a
    /// journey has said.
    listing: Option<Value>,
    /// The status `/hc/` answers.
    health: &'static str,
    /// Every request it received.
    received: Vec<Request>,
}

/// One loopback host, which answers a printer read as its [`Mood`] says.
#[derive(Debug)]
pub struct Host {
    /// Where it listens.
    pub address: std::net::SocketAddr,
    /// What it holds.
    held: Arc<Mutex<Held>>,
    /// Its accepting task.
    serving: JoinHandle<()>,
}

impl Host {
    /// `Obico`'s REST API, admitting `token`, serving the recorded printer
    /// watching the journey's open print: the recording's `current_print`
    /// with its identifier made [`ACTIVE_PRINT`].
    pub async fn rest(token: &str) -> Self {
        let host = Self::start(Some(token.to_owned())).await;
        host.answer(|answer| answer["current_print"]["id"] = json!(ACTIVE_PRINT));
        host
    }

    /// The detector's `ml_api`, answering its health check `200`.
    pub async fn ml_api() -> Self {
        Self::start(None).await
    }

    /// Start one host.
    async fn start(token: Option<String>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let address = listener.local_addr().expect("the bound address");
        let held = Arc::new(Mutex::new(Held {
            mood: Mood::Answering,
            any_printer: false,
            answer: recorded(),
            holds_recorded: true,
            others: Vec::new(),
            listing: None,
            health: "200 OK",
            received: Vec::new(),
        }));
        let serving_held = Arc::clone(&held);
        let serving_token = token;
        let serving = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let held = Arc::clone(&serving_held);
                let token = serving_token.clone();
                tokio::spawn(async move { respond(stream, &held, token.as_deref()).await });
            }
        });
        Self {
            address,
            held,
            serving,
        }
    }

    /// Its address, as the configuration names it.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The answer it serves now.
    pub fn served(&self) -> Value {
        self.held.lock().expect("the host holds").answer.clone()
    }

    /// Change the answer it serves from now on.
    pub fn answer(&self, change: impl FnOnce(&mut Value)) {
        change(&mut self.held.lock().expect("the host holds").answer);
    }

    /// A new snapshot, as `Obico` takes one from the camera, scored `score`:
    /// the recorded snapshot's address with its `digest` made `snapshot`,
    /// since `Obico` names every snapshot it takes by a digest of its own.
    pub fn scores(&self, snapshot: u64, score: f64) {
        self.answer(|answer| {
            let recorded = answer["pic"]["img_url"]
                .as_str()
                .expect("the recording names a snapshot")
                .to_owned();
            let (address, _) = recorded
                .split_once("?digest=")
                .expect("the recorded snapshot carries a digest");
            answer["pic"]["img_url"] = json!(format!("{address}?digest={snapshot}"));
            answer["normalized_p"] = json!(score);
        });
    }

    /// Hold another printer beside the recorded one from now on: the
    /// recording, with no print, changed by `change` — which gives it its own
    /// `id` and `name`, and an `archived_at` to archive it.
    pub fn holds_another(&self, change: impl FnOnce(&mut Value)) {
        let mut printer = recorded();
        printer["current_print"] = Value::Null;
        change(&mut printer);
        self.held
            .lock()
            .expect("the host holds")
            .others
            .push(printer);
    }

    /// Hold no printer at all from now on, the recorded one included: the
    /// list is empty, and every record is not found.
    pub fn holds_no_printer(&self) {
        let mut held = self.held.lock().expect("the host holds");
        held.holds_recorded = false;
        held.others.clear();
    }

    /// Answer its list with `body` from now on, whatever it holds: a list no
    /// `Obico` would send.
    pub fn lists(&self, body: Value) {
        self.held.lock().expect("the host holds").listing = Some(body);
    }

    /// Answer a printer read this way from now on.
    pub fn answers(&self, mood: Mood) {
        self.held.lock().expect("the host holds").mood = mood;
    }

    /// Answer its one record at every printer's path from now on.
    pub fn answers_every_printer(&self) {
        self.held.lock().expect("the host holds").any_printer = true;
    }

    /// Stop listening, so a connection is refused.
    pub fn stop(&self) {
        self.serving.abort();
    }

    /// Answer `/hc/` with this status line from now on.
    pub fn health(&self, status: &'static str) {
        self.held.lock().expect("the host holds").health = status;
    }

    /// Every request it received.
    pub fn received(&self) -> Vec<Request> {
        self.held.lock().expect("the host holds").received.clone()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

/// Answer a read of the printer list, or of one printer's record.
fn printers(held: &Held, path: &str) -> (&'static str, Vec<u8>) {
    if path == "/api/v1/printers/" {
        if let Some(listing) = &held.listing {
            return ("200 OK", listing.to_string().into_bytes());
        }
        let listed: Vec<Value> = held
            .holds_recorded
            .then(|| held.answer.clone())
            .into_iter()
            .chain(held.others.iter().cloned())
            .collect();
        return ("200 OK", Value::Array(listed).to_string().into_bytes());
    }
    let id = held.answer["id"].as_i64().unwrap_or_default();
    let other = held.others.iter().find(|printer| {
        printer["archived_at"].is_null() && path == format!("/api/v1/printers/{}/", printer["id"])
    });
    if held.any_printer || (held.holds_recorded && path == format!("/api/v1/printers/{id}/")) {
        ("200 OK", held.answer.to_string().into_bytes())
    } else if let Some(other) = other {
        ("200 OK", other.to_string().into_bytes())
    } else {
        ("404 Not Found", br#"{"detail":"Not found."}"#.to_vec())
    }
}

/// Read one request, keep it, and answer it.
async fn respond(mut stream: TcpStream, held: &Mutex<Held>, token: Option<&str>) {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
        }
    }
    let text = String::from_utf8_lossy(&request).into_owned();
    let mut lines = text.split("\r\n");
    let line = lines.next().unwrap_or_default().to_owned();
    let headers: Vec<String> = lines
        .filter(|header| !header.is_empty())
        .map(str::to_owned)
        .collect();
    let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
    let (status, body, mood) = {
        let mut held = held.lock().expect("the host holds");
        let mood = held.mood;
        held.received.push(Request {
            line: line.clone(),
            headers: headers.clone(),
            at: Instant::now(),
        });
        let (status, body) = match token {
            None if path == "/hc/" => (held.health, b"ok".to_vec()),
            None => ("404 Not Found", Vec::new()),
            Some(token) => {
                let bearer = format!("authorization: bearer {token}");
                let admitted = headers
                    .iter()
                    .any(|header| header.eq_ignore_ascii_case(&bearer));
                if !admitted {
                    (
                        "403 Forbidden",
                        br#"{"detail":"Authentication credentials were not provided."}"#.to_vec(),
                    )
                } else if line.starts_with("GET ") && path.starts_with("/api/v1/printers/") {
                    printers(&held, &path)
                } else if line.starts_with("POST ") && path.contains("/acknowledge_alert/") {
                    ("200 OK", b"{}".to_vec())
                } else {
                    ("404 Not Found", br#"{"detail":"Not found."}"#.to_vec())
                }
            }
        };
        (status, body, mood)
    };
    let reading = line.starts_with("GET ") && path.starts_with("/api/v1/printers/");
    if reading && status.starts_with("200") {
        match mood {
            Mood::Answering => {}
            Mood::Hanging => {
                tokio::time::sleep(std::time::Duration::from_secs(8)).await;
                return;
            }
            Mood::Failing => {
                let failed = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(failed.as_bytes()).await;
                let _ = stream.shutdown().await;
                return;
            }
            Mood::BreakingOff | Mood::BreakingOffLate => {
                if mood == Mood::BreakingOffLate {
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
                let cut = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(cut.as_bytes()).await;
                let _ = stream.write_all(&body[..body.len() / 2]).await;
                let _ = stream.shutdown().await;
                return;
            }
        }
    }
    let preamble = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if stream.write_all(preamble.as_bytes()).await.is_err() {
        return;
    }
    let _ = stream.write_all(&body).await;
    let _ = stream.shutdown().await;
}
