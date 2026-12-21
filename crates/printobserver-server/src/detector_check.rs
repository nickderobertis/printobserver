//! Whether the failure detector's record is being read, asked before a print.
//!
//! The status says a print is unchecked once it is running; this asks the same
//! question with no print open, so a client can learn before one starts that
//! the detector would never be read, and what to do about it. The answer is
//! ready only when a printer is known — configured, named by `Obico`'s
//! webhook, or the one `Obico` lists — and its record was read for this answer
//! just now: a read made before it says nothing about whether one would work
//! now. The check sends nothing to the printer, opens no print and writes no
//! record.

use std::sync::Arc;

use printobserver_obico::{
    ObicoPrinterId, ObicoScoring, PRINTER_ID_SETTING, PrinterCheck, PrinterSource, ReadFailure,
};
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};

/// Where the printer whose record the detector's status reads came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum DetectorPrinterSource {
    /// `[obico] printer_id` names it.
    Configured,
    /// The last body `Obico`'s webhook posted named it.
    Webhook,
    /// No printer was named, and it is the one printer `Obico` lists.
    Found,
    /// No printer is known.
    None,
}

impl From<PrinterSource> for DetectorPrinterSource {
    fn from(source: PrinterSource) -> Self {
        match source {
            PrinterSource::Configured => Self::Configured,
            PrinterSource::Webhook => Self::Webhook,
            PrinterSource::Found => Self::Found,
        }
    }
}

/// Whether the failure detector's record is being read, which printer it is
/// read of and where that printer came from, why not when it is not, and
/// what to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(
    crate = "printobserver_types::schemars",
    transform = every_field_is_sent,
    extend("x-fixed-flat-answer" = true)
)]
// Its fields are private, it is made by `DetectorReadiness::ready` or
// `DetectorReadiness::not_ready` alone, and it is only ever sent — never read —
// so a ready answer carrying a reason, or one naming no printer, cannot be
// built. A plain comment rather than a doc comment, because the doc comment is
// the published schema's description.
pub struct DetectorReadiness {
    /// True only when a printer is known and its record was read for this
    /// answer.
    ready: bool,
    /// `Obico`'s own identifier for the printer whose record is read; null
    /// when none is known.
    printer_id: Option<ObicoPrinterId>,
    /// Where that printer came from: `configured`, `webhook`, `found`, or
    /// `none` when no printer is known.
    printer_source: DetectorPrinterSource,
    /// Why it is not ready, in one plain sentence; null when it is.
    reason: Option<String>,
    /// What to do about it; null when it is ready.
    next_step: Option<String>,
}

impl DetectorReadiness {
    /// A printer whose record was read just now.
    fn ready(printer_id: ObicoPrinterId, source: PrinterSource) -> Self {
        Self {
            ready: true,
            printer_id: Some(printer_id),
            printer_source: source.into(),
            reason: None,
            next_step: None,
        }
    }

    /// A detector whose record is not being read, why, and what to do.
    fn not_ready(
        printer: Option<(ObicoPrinterId, PrinterSource)>,
        reason: String,
        next_step: String,
    ) -> Self {
        Self {
            ready: false,
            printer_id: printer.map(|(id, _)| id),
            printer_source: printer
                .map_or(DetectorPrinterSource::None, |(_, source)| source.into()),
            reason: Some(reason),
            next_step: Some(next_step),
        }
    }

    /// Whether the detector's record is being read.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        self.ready
    }
}

/// Declare every field of the answer required, the ones that are null when it
/// is ready included: each is always sent, its null meaning what its
/// description says, rather than left out.
fn every_field_is_sent(schema: &mut printobserver_types::schemars::Schema) {
    use printobserver_types::serde_json::Value;
    let named: Vec<Value> = schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|properties| properties.keys().cloned().map(Value::String).collect())
        .unwrap_or_default();
    schema.insert("required".to_owned(), Value::Array(named));
}

/// The command that runs this check, spelled from the operation it reaches.
fn check_command() -> String {
    format!(
        "printobserver {}",
        crate::operations::command_for(crate::operations::CHECK_DETECTOR)
    )
}

/// What the check reads: the same reader of `Obico`'s record the observations
/// use, so a printer the check finds is the one they read; none when
/// `Obico`'s API is not configured.
#[derive(Debug, Clone)]
pub struct DetectorCheck {
    /// The reader, when `[obico] url` and `access_token` are configured.
    scoring: Option<Arc<ObicoScoring>>,
}

impl DetectorCheck {
    /// The check through `scoring`, or of a server with no `Obico` API.
    #[must_use]
    pub const fn new(scoring: Option<Arc<ObicoScoring>>) -> Self {
        Self { scoring }
    }

    /// Run the check: find the printer when none is known, and read its
    /// record.
    pub async fn run(&self) -> DetectorReadiness {
        let Some(scoring) = &self.scoring else {
            return DetectorReadiness::not_ready(
                None,
                "No Obico API is configured, so the failure detector's record is never read."
                    .to_owned(),
                "Write url and access_token under [obico] in this server's configuration, \
                 naming Obico's own address and an access token of its user, and restart the \
                 server."
                    .to_owned(),
            );
        };
        let check_command = check_command();
        match scoring.check().await {
            PrinterCheck::Read { printer, source } => DetectorReadiness::ready(printer, source),
            PrinterCheck::Unknown { reason } => DetectorReadiness::not_ready(
                None,
                format!("{}.", capitalized(&reason)),
                format!(
                    "Write {PRINTER_ID_SETTING} in this server's configuration, naming the Obico \
                     printer to read, and restart the server; then run `{check_command}` again."
                ),
            ),
            PrinterCheck::Failed {
                printer,
                failure,
                detail,
            } => {
                let read = if printer.is_some() {
                    "The printer's record could not be read"
                } else {
                    "Obico's list of printers could not be read"
                };
                let reason = format!("{read}: {detail}.");
                let next_step = match failure {
                    ReadFailure::Unreachable => format!(
                        "Check that Obico is running and that [obico] url names its address, \
                         then run `{check_command}` again."
                    ),
                    ReadFailure::Refused => format!(
                        "Write an access token Obico accepts as [obico] access_token, restart \
                         the server, then run `{check_command}` again."
                    ),
                    ReadFailure::NotFound => format!(
                        "Check that the printer is still in Obico, and that \
                         {PRINTER_ID_SETTING}, if it is written, names it; then run \
                         `{check_command}` again."
                    ),
                    ReadFailure::Unreadable => format!(
                        "Check that [obico] url names Obico itself rather than another \
                         service, then run `{check_command}` again."
                    ),
                };
                DetectorReadiness::not_ready(printer, reason, next_step)
            }
        }
    }
}

/// A reason the adapter writes as a clause, begun as a sentence.
fn capitalized(clause: &str) -> String {
    let mut characters = clause.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}
