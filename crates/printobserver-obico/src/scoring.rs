//! Reading Obico's own record of the printer's live prediction, for the
//! detector's status.
//!
//! Obico keeps, on the printer, the print it is watching (`current_print`), its
//! latest snapshot (`pic`) and the latest score of it (`normalized_p`), and
//! answers all three on `GET /api/v1/printers/{id}/` — the one read this makes,
//! once per observation interval, with the bearer `access_token` of
//! `[obico]`. Obico refuses the printer's own token there. A print's
//! per-frame `prediction_json` is not read: Obico writes it only once the
//! print has ended.
//!
//! # What of the answer is kept
//!
//! The answer carries the printer's own credential, `auth_token`, beside the
//! three fields this needs. So the answer is read into a shape naming only
//! those three, and nothing else of it is held, logged, stored or forwarded;
//! a refusal names the address and the status Obico answered, and never the
//! body. The snapshot and the score are kept only as a fingerprint that moves
//! when either does, which is the evidence the supervision core reads
//! ([`printobserver_core::scoring`]).
//!
//! # Which printer
//!
//! The printer is the one `[obico] printer_id` names, when it names one;
//! otherwise the one the last body Obico posted named as `printer.id` — every
//! body it posts names it; and otherwise the one Obico itself lists. With
//! neither of the first two, the read is a search instead: `GET
//! /api/v1/printers/`, every printer of the token's user, archived ones left
//! out. Exactly one left is the printer, and the search's own entry for it is
//! that interval's read — the list carries each printer's whole record — so a
//! search stands in the place of a record read and never beside it. None, or
//! several, is no guess: nothing is read, and the reason names how many there
//! are, each one's id and name, and the setting to write. A printer found is
//! remembered, logged once, and searched for again only after a read of its
//! record answers not found, or once the server starts again.

use core::fmt;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};
use std::sync::{Arc, Mutex, PoisonError};

use printobserver_core::{ScoringProbe, ScoringRead, ScoringReading};
use printobserver_types::schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::serde_json::Value;
use printobserver_types::{EventKind, Timestamp};
use printobserver_vision_api::{BoxFuture, ProviderPrint};

use crate::events::ObicoFailureAlertPayload;
use crate::vision::{DEFAULT_FETCH_TIMEOUT, ObicoApi, ObicoVisionError};
use printobserver_types::EventPayload as _;

/// The path, under Obico's own address, every printer of the token's user is
/// listed at.
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] suppressions.toml has the reason.
const PRINTERS_PATH: &str = "/api/v1/printers/";

/// The setting a printer is named by when Obico has none or several, as every
/// reason saying so names it.
pub const PRINTER_ID_SETTING: &str = "[obico] printer_id";

/// The path, under Obico's own address, one printer's record is read at.
fn printer_path(printer_id: ObicoPrinterId) -> String {
    let id = printer_id.get();
    // llmlint: ignore[contracts_have_one_source_or_a_drift_gate] suppressions.toml has the reason.
    format!("/api/v1/printers/{id}/")
}

/// Obico's own identifier for one printer: a whole number from 1, which is
/// what Obico's database mints and the number in its printer page's address.
/// On the wire it is that number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(crate = "printobserver_types::serde", into = "i64", try_from = "i64")]
pub struct ObicoPrinterId(i64);

impl TryFrom<i64> for ObicoPrinterId {
    type Error = &'static str;

    fn try_from(id: i64) -> Result<Self, Self::Error> {
        Self::new(id)
    }
}

impl From<ObicoPrinterId> for i64 {
    fn from(id: ObicoPrinterId) -> Self {
        id.0
    }
}

impl JsonSchema for ObicoPrinterId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        std::borrow::Cow::Borrowed("ObicoPrinterId")
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "integer",
            "format": "int64",
            "minimum": 1,
            "title": "ObicoPrinterId",
            "description": "Obico's own identifier for one printer: a whole number from 1, the number in its printer page's address."
        })
    }
}

impl ObicoPrinterId {
    /// The printer this number names.
    ///
    /// # Errors
    ///
    /// Answers why a number below 1 names no printer of Obico's.
    pub const fn new(id: i64) -> Result<Self, &'static str> {
        if id < 1 {
            return Err("it must be Obico's own identifier for a printer, a whole number from 1");
        }
        Ok(Self(id))
    }

    /// The number itself.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// The printer the last body Obico posted named, shared between the adapter
/// that reads those bodies and the reader of the printer's record.
#[derive(Debug, Clone, Default)]
pub struct KnownPrinter(Arc<Mutex<Option<ObicoPrinterId>>>);

impl KnownPrinter {
    /// Nothing known yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Note the printer one body Obico posted names, when it names one.
    pub(crate) fn note_body(&self, body: &[u8]) {
        let named = printobserver_types::serde_json::from_slice::<Value>(body)
            .ok()
            .and_then(|document| document.get("printer")?.get("id")?.as_i64())
            .and_then(|id| ObicoPrinterId::new(id).ok());
        if let Some(id) = named {
            *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(id);
        }
    }

    /// The printer last named, when one has been.
    #[must_use]
    pub fn get(&self) -> Option<ObicoPrinterId> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Obico's printer answer, as far as the status reads it: which printer it
/// is, and the three fields the status needs. What is not named here — the
/// printer's own `auth_token` above all — is never read into anything.
///
/// Each of the four is one Obico always sends, `null` where it has nothing, so
/// an answer missing one is no printer record of Obico's and is refused rather
/// than read as a printer watching nothing.
#[derive(Deserialize)]
#[serde(crate = "printobserver_types::serde")]
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] suppressions.toml has the reason.
struct PrinterAnswer {
    /// Which printer this is.
    id: i64,
    /// The print Obico is watching, when it is watching one.
    #[serde(deserialize_with = "present")]
    current_print: Option<CurrentPrint>,
    /// The latest snapshot, when Obico has taken one.
    #[serde(deserialize_with = "present")]
    pic: Option<Snapshot>,
    /// The latest score of it, when Obico has scored one.
    #[serde(deserialize_with = "present")]
    normalized_p: Option<f64>,
}

/// One entry of Obico's printer list, as far as the search reads it: which
/// printer it is, what it is called, and whether it was archived. The rest of
/// the entry is read as a [`PrinterAnswer`] only for the one printer found.
#[derive(Deserialize)]
#[serde(crate = "printobserver_types::serde")]
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] suppressions.toml has the reason.
struct ListedPrinter {
    /// Which printer this is: an entry naming no printer Obico could have
    /// refuses the whole list.
    id: ObicoPrinterId,
    /// What its owner called it.
    #[serde(deserialize_with = "present")]
    name: Option<String>,
    /// When it was archived; `null` for a printer in use.
    #[serde(deserialize_with = "present")]
    archived_at: Option<Value>,
}

/// The latest snapshot Obico holds of the printer: where it is kept, which a
/// new snapshot moves.
#[derive(Deserialize)]
#[serde(crate = "printobserver_types::serde")]
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] suppressions.toml has the reason.
struct Snapshot {
    /// Where Obico keeps it.
    img_url: String,
}

/// The print Obico is watching, as far as it is matched to one of this
/// system's.
#[derive(Deserialize)]
#[serde(crate = "printobserver_types::serde")]
// llmlint: ignore[contracts_have_one_source_or_a_drift_gate] suppressions.toml has the reason.
struct CurrentPrint {
    /// Obico's own identifier for it.
    id: i64,
    /// The file it is printing.
    #[serde(deserialize_with = "present")]
    filename: Option<String>,
    /// When it started, as Obico writes an instant: refused when it is text
    /// that is not one, because an identity matched on a start nobody can read
    /// is matched on nothing.
    #[serde(deserialize_with = "an_instant")]
    started_at: Option<Timestamp>,
}

/// Read a value that may be `null` but may not be missing.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: printobserver_types::serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

/// Read an instant Obico writes, `null` when it wrote none; text that is not
/// an instant is refused.
fn an_instant<'de, D>(deserializer: D) -> Result<Option<Timestamp>, D::Error>
where
    D: printobserver_types::serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)?
        .map(|text| {
            text.parse::<Timestamp>().map_err(|_| {
                printobserver_types::serde::de::Error::custom("`started_at` is not an instant")
            })
        })
        .transpose()
}

impl PrinterAnswer {
    /// What the supervision core reads of it.
    fn reading(&self) -> ScoringReading {
        let mut hasher = DefaultHasher::new();
        self.pic
            .as_ref()
            .map(|snapshot| snapshot.img_url.as_str())
            .hash(&mut hasher);
        self.normalized_p.map(f64::to_bits).hash(&mut hasher);
        ScoringReading {
            print: self.current_print.as_ref().map(|print| ProviderPrint {
                id: print.id,
                file_name: print.filename.clone().filter(|name| !name.is_empty()),
                started_at: print.started_at,
            }),
            evidence: hasher.finish(),
        }
    }
}

/// Where the printer whose record is read came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrinterSource {
    /// `[obico] printer_id` names it.
    Configured,
    /// The last body Obico posted named it.
    Webhook,
    /// It is the one printer Obico lists.
    Found,
}

/// Why a read of Obico's API did not answer a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadFailure {
    /// Obico did not answer in time, or could not be reached at all.
    Unreachable,
    /// Obico refused the configured `access_token`.
    Refused,
    /// Obico has no such printer.
    NotFound,
    /// Obico answered something else: another status, or a body that is not
    /// what it sends.
    Unreadable,
}

/// What a check of the detector's record found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrinterCheck {
    /// The printer's record was read just now.
    Read {
        /// The printer read.
        printer: ObicoPrinterId,
        /// Where it came from.
        source: PrinterSource,
    },
    /// No printer is known and Obico lists none, or several: the reason says
    /// how many, which, and the setting to write.
    Unknown {
        /// Why no printer is known.
        reason: String,
    },
    /// A read failed: the search, when `printer` is none, and otherwise the
    /// printer's own record.
    Failed {
        /// The printer whose record was asked for, and where it came from.
        printer: Option<(ObicoPrinterId, PrinterSource)>,
        /// What kind of failure it was.
        failure: ReadFailure,
        /// What failed, in this adapter's own words.
        detail: String,
    },
}

/// What one request of Obico's API answered.
enum Answered {
    /// A body, read whole, under a success status.
    Body(Vec<u8>),
    /// No body to read, and why.
    Failed(ReadFailure, String),
}

/// What a search of Obico's printer list found.
enum Search {
    /// Exactly one printer, and its record as the list carries it.
    One(ObicoPrinterId, ScoringReading),
    /// None, or several, and the reason saying which.
    NotOne(String),
    /// The list could not be read.
    Failed(ReadFailure, String),
}

/// The reader of Obico's printer record.
#[derive(Clone)]
pub struct ObicoScoring {
    /// The HTTP client it is read with.
    client: reqwest::Client,
    /// Obico's own API.
    api: ObicoApi,
    /// The printer `[obico] printer_id` names, when it names one.
    configured: Option<ObicoPrinterId>,
    /// The printer the last body Obico posted named.
    known: KnownPrinter,
    /// The one printer a search of Obico's list found, until a read of its
    /// record answers not found.
    found: Arc<Mutex<Option<ObicoPrinterId>>>,
}

impl fmt::Debug for ObicoScoring {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ObicoScoring")
            .field("api", &self.api)
            .field("configured", &self.configured)
            .finish_non_exhaustive()
    }
}

impl ObicoScoring {
    /// The reader against one API, of the printer configured or, failing
    /// that, the one Obico last named or, failing both, the one it lists.
    ///
    /// # Errors
    ///
    /// Returns [`ObicoVisionError`] when the HTTP client cannot be built.
    pub fn new(
        api: ObicoApi,
        configured: Option<ObicoPrinterId>,
        known: KnownPrinter,
    ) -> Result<Self, ObicoVisionError> {
        let client = reqwest::Client::builder()
            .timeout(DEFAULT_FETCH_TIMEOUT)
            .build()
            .map_err(|error| ObicoVisionError::of(error.to_string()))?;
        Ok(Self {
            client,
            api,
            configured,
            known,
            found: Arc::new(Mutex::new(None)),
        })
    }

    /// The printer to read, and where it came from, when one is known.
    fn printer(&self) -> Option<(ObicoPrinterId, PrinterSource)> {
        self.configured
            .map(|id| (id, PrinterSource::Configured))
            .or_else(|| self.known.get().map(|id| (id, PrinterSource::Webhook)))
            .or_else(|| {
                self.found
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .map(|id| (id, PrinterSource::Found))
            })
    }

    /// Forget a found printer whose record answered not found, so the next
    /// read searches again.
    fn lost(&self, printer: ObicoPrinterId, source: PrinterSource, failure: ReadFailure) {
        if source == PrinterSource::Found && failure == ReadFailure::NotFound {
            let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
            if *found == Some(printer) {
                *found = None;
            }
        }
    }

    /// Read the record once, of the printer configured, named or found — or,
    /// with none of them, search for it, the search standing as this read.
    ///
    /// Polled where the observation that asks for it is, inside the server's
    /// runtime, as a frame's fetch is: the client's connections are that
    /// runtime's.
    async fn read_known(&self) -> ScoringRead {
        let Some((printer_id, source)) = self.printer() else {
            return match self.search().await {
                Search::One(_, reading) => ScoringRead::Read(reading),
                Search::NotOne(reason) => ScoringRead::NotRead(reason),
                Search::Failed(_, detail) => ScoringRead::Failed(detail),
            };
        };
        match self.read(printer_id).await {
            Ok(answer) => ScoringRead::Read(answer.reading()),
            Err((failure, detail)) => {
                self.lost(printer_id, source, failure);
                ScoringRead::Failed(detail)
            }
        }
    }

    /// Whether the detector's record can be read right now: the printer
    /// configured, named or found — searched for when none is — and then its
    /// own record, read for this answer whatever was read before it.
    pub async fn check(&self) -> PrinterCheck {
        let (printer, source) = match self.printer() {
            Some(known) => known,
            None => match self.search().await {
                Search::One(printer, _) => (printer, PrinterSource::Found),
                Search::NotOne(reason) => return PrinterCheck::Unknown { reason },
                Search::Failed(failure, detail) => {
                    return PrinterCheck::Failed {
                        printer: None,
                        failure,
                        detail,
                    };
                }
            },
        };
        match self.read(printer).await {
            Ok(_) => PrinterCheck::Read { printer, source },
            Err((failure, detail)) => {
                self.lost(printer, source, failure);
                PrinterCheck::Failed {
                    printer: Some((printer, source)),
                    failure,
                    detail,
                }
            }
        }
    }

    /// Ask Obico for every printer of the token's user, leave out archived
    /// ones, and remember the one left when exactly one is.
    async fn search(&self) -> Search {
        let url = self.url_of(PRINTERS_PATH);
        let body = match self.get(&url).await {
            Answered::Body(body) => body,
            Answered::Failed(failure, detail) => return Search::Failed(failure, detail),
        };
        let unreadable = || {
            Search::Failed(
                ReadFailure::Unreadable,
                format!("{url} answered with a body that is not Obico's list of printers"),
            )
        };
        // Read as values first: the record of the one found is read again
        // whole, and the others' are never read past their id and name.
        let Ok(entries) = printobserver_types::serde_json::from_slice::<Vec<Value>>(&body) else {
            return unreadable();
        };
        let mut live = Vec::new();
        for entry in entries {
            let Ok(listed) = ListedPrinter::deserialize(&entry) else {
                return unreadable();
            };
            if listed.archived_at.is_none() {
                live.push((listed, entry));
            }
        }
        let [(listed, entry)] = live.as_slice() else {
            return Search::NotOne(not_one(live.iter().map(|(listed, _)| listed)));
        };
        let printer = listed.id;
        let Ok(answer) = PrinterAnswer::deserialize(entry) else {
            return unreadable();
        };
        let mut found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        // Logged once per finding, on the same transition the server journeys
        // prove happens once and again only after a record is not found
        // (`detector.rs`, counting the searches); asserting the line itself
        // would mean running the server out of the test's process to read its
        // standard error, a cost no regression in one log line repays.
        if *found != Some(printer) {
            let name = listed.name.as_deref().unwrap_or_default();
            eprintln!(
                "printobserver: no {PRINTER_ID_SETTING} is configured and Obico lists one \
                 printer, {} \"{name}\", so its failure scores are read",
                printer.get()
            );
        }
        *found = Some(printer);
        Search::One(printer, answer.reading())
    }

    /// The address of one path under Obico's own.
    fn url_of(&self, path: &str) -> String {
        format!("{}{path}", self.api.url().as_str().trim_end_matches('/'))
    }

    /// One `GET` under the configured bearer token, read whole.
    async fn get(&self, url: &str) -> Answered {
        let response = match self
            .client
            .get(url)
            .bearer_auth(self.api.token_text())
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) if error.is_timeout() => {
                return Answered::Failed(
                    ReadFailure::Unreachable,
                    format!(
                        "{url} did not answer within {}s",
                        DEFAULT_FETCH_TIMEOUT.as_secs()
                    ),
                );
            }
            Err(error) => {
                return Answered::Failed(
                    ReadFailure::Unreachable,
                    format!("{url} could not be reached: {}", error.without_url()),
                );
            }
        };
        let status = response.status();
        if !status.is_success() {
            let failure = match status {
                reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN => {
                    ReadFailure::Refused
                }
                reqwest::StatusCode::NOT_FOUND => ReadFailure::NotFound,
                _ => ReadFailure::Unreadable,
            };
            return Answered::Failed(failure, format!("{url} answered {status}"));
        }
        match response.bytes().await {
            Ok(body) => Answered::Body(body.to_vec()),
            Err(_) => Answered::Failed(
                ReadFailure::Unreachable,
                format!("{url} answered {status} and then broke off"),
            ),
        }
    }

    /// Read one printer's record.
    async fn read(
        &self,
        printer_id: ObicoPrinterId,
    ) -> Result<PrinterAnswer, (ReadFailure, String)> {
        let url = self.url_of(&printer_path(printer_id));
        let body = match self.get(&url).await {
            Answered::Body(body) => body,
            Answered::Failed(failure, detail) => return Err((failure, detail)),
        };
        match printobserver_types::serde_json::from_slice::<PrinterAnswer>(&body) {
            Ok(answer) if answer.id == printer_id.get() => Ok(answer),
            Ok(_) => Err((
                ReadFailure::Unreadable,
                format!("{url} answered 200 OK with the record of another printer"),
            )),
            // The body is not quoted: it carries the printer's own credential.
            Err(_) => Err((
                ReadFailure::Unreadable,
                format!("{url} answered 200 OK with a body that is not Obico's printer record"),
            )),
        }
    }
}

/// Why a search found no one printer to read: how many Obico lists, each
/// one's id and name, and the setting that names one.
fn not_one<'a>(listed: impl ExactSizeIterator<Item = &'a ListedPrinter>) -> String {
    let count = listed.len();
    if count == 0 {
        return format!(
            "no Obico printer is known: no {PRINTER_ID_SETTING} is configured, Obico has \
             posted nothing naming one since this server started, and Obico lists 0 printers \
             that are not archived; add this printer to Obico, or write {PRINTER_ID_SETTING} \
             naming it"
        );
    }
    let each: Vec<String> = listed
        .map(|printer| {
            format!(
                "{} \"{}\"",
                printer.id.get(),
                printer.name.as_deref().unwrap_or_default()
            )
        })
        .collect();
    format!(
        "no Obico printer is known: no {PRINTER_ID_SETTING} is configured, Obico has posted \
         nothing naming one since this server started, and Obico lists {count} printers that \
         are not archived ({}), so which one to read is not guessed; write {PRINTER_ID_SETTING} \
         naming one of them",
        each.join(", ")
    )
}

impl ScoringProbe for ObicoScoring {
    fn read_scoring(&self) -> BoxFuture<'_, ScoringRead> {
        Box::pin(self.read_known())
    }

    fn alert_kind(&self) -> EventKind {
        ObicoFailureAlertPayload::kind()
    }
}
