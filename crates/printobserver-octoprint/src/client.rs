//! The printer port, spoken to one `OctoPrint` instance.
//!
//! This is the only place in this repository that names an `OctoPrint` path, and
//! a check refuses one named anywhere else. Every path is a constant of this
//! module and every body is built from a bounded value here: no method of the
//! port takes text, so nothing a caller supplies reaches the instance except the
//! one file name [`PrinterPort::start`] and the reads of one file take, which
//! is percent-encoded into a single path segment.
//!
//! # Reading, and acting
//!
//! Reading is `GET /api/printer` and `GET /api/job`, and for the files the
//! instance holds `GET /api/files/local/<name>`, `GET /api/files?recursive=true`
//! and, for a file whose record shows no analysis,
//! `GET /api/files/local?force=true`. A printer that is not operational —
//! closed, offline, offline after an error — is refused by `GET /api/printer`
//! with `409`; that refusal is read against `GET /api/connection`, and a
//! connection that says the printer is offline or in error is answered as a
//! snapshot in that state rather than as a conflict, because it is the state
//! the printer is in rather than a request it could not take. The push socket
//! is [`crate::push`]'s, and the one command sent as a line is `M114`, whose
//! reply [`PrinterPort::read_position`] reads off a push socket of its own.
//! Acting is `POST` to `/api/job`, `/api/printer/printhead` — the feedrate
//! factor, and every move and home `PrinterCommand` names — `/api/printer/tool`,
//! `/api/printer/bed`, `/api/printer/chamber` and — for the part-cooling fan,
//! the chamber's fans and input shaping alone — `/api/printer/command`. The
//! scripts the instance sends around a pause and a resume are read from
//! `GET /api/settings`. Every
//! acting endpoint answers `204 No Content` on success, so what happened is read
//! from the status rather than from a body.
//!
//! `start` is the one action that is two requests. The port takes the name of
//! the file to print and `POST /api/job` starts whatever is *selected*, so this
//! selects the named file first and then starts it. Selecting and printing in
//! one request would collapse them, but it would also make a start that failed
//! indistinguishable from a selection that did.
//!
//! # Reading a file's own G-code
//!
//! [`PrinterPort::extruded_to`] reads the file's facts and then downloads it
//! from the link those facts name, through the same authenticated request as
//! every other read — but only the **path** of that link, sent to the
//! configured instance: the key is never sent to a host the link names. The
//! download is streamed through [`crate::gcode`] and the connection closed the
//! moment the position is reached, so the file is never held whole and the
//! rest of it need never arrive.
//!
//! [`PrinterPort::read_gcode`] follows the same link and streams the whole
//! body into the caller's sink, a piece at a time, for a reader that needs the
//! file from its first byte to its last.
//!
//! [`PrinterPort::filament_types`] follows the same link for the other end of
//! the file: it asks for only the last [`TAIL_BYTES`] with a suffix `Range`,
//! which is where a slicer writes the settings it sliced with
//! ([`crate::settings`]). An instance that ignores the range is read no
//! further than that bound, and a file longer than it is refused rather than
//! downloaded whole.
//!
//! # What each status means
//!
//! `401` and `403` are the key: `OctoPrint` answers both to a request whose
//! `X-Api-Key` it does not know. `409` is a state conflict, which is what
//! `OctoPrint` answers a pause with no print running, a start with one already
//! running, and a read of a printer that is not operational. Every other
//! non-success status is a refusal carrying `OctoPrint`'s own words, so the
//! layer above can tell "the machine will not" from "the machine is not there".

use core::fmt::Write as _;
use core::ops::ControlFlow;

use printobserver_printer_api::{
    Adjustable, AxisPosition, ChamberFanMode, FileFacts, GcodeSink, HomeAxes, PrintedExtent,
    ToolFilament,
};
use printobserver_printer_api::{
    BoxFuture, BoxStream, JobSnapshot, PauseScripts, PrinterCommand, PrinterError, PrinterPort,
    PrinterPush, PrinterSnapshot,
};
use printobserver_types::{FileName, Timestamp};
use serde_json::json;

use crate::config::{FanSupport, OctoPrintConfig};
use crate::convert::{
    CHAMBER_FAN_AUTOMATIC_COMMAND, CHAMBER_FAN_SET_COMMAND, FAN_PWM_PARAMETER, FAN_SET_COMMAND,
    fan_pwm_of_percent, percent_of_multiplier,
};
use crate::gcode::ExtrudedTo;
use crate::http::{self, Method, Response, Sink, Tailed, Transport};
use crate::push::Taken;
use crate::settings::{TAIL_BYTES, Tail, filament_types_in};
use crate::wire::{
    ConnectionPayload, DownloadLink, DownloadPath, FilePayload, JobPayload, ListingPayload,
    PrinterPayload, TOOL_PREFIX,
};

/// Reading the printer.
const PRINTER_PATH: &str = "/api/printer?history=false";
/// Reading the job.
const JOB_PATH: &str = "/api/job";
/// Reading the serial connection, which is where a printer that is not
/// operational says what it is instead.
const CONNECTION_PATH: &str = "/api/connection";
/// Acting on the job: starting, pausing, resuming and cancelling.
const JOB_COMMAND_PATH: &str = "/api/job";
/// Acting on the print head, which is where the feedrate factor lives.
const PRINTHEAD_PATH: &str = "/api/printer/printhead";
/// Acting on a tool: its target temperature, and the flowrate factor.
const TOOL_PATH: &str = "/api/printer/tool";
/// Acting on the bed.
const BED_PATH: &str = "/api/printer/bed";
/// Acting on the chamber: its target, which `OctoPrint` refuses with `409`
/// while its printer profile says the printer has no heated chamber.
const CHAMBER_PATH: &str = "/api/printer/chamber";
/// Sending one of this crate's own commands, which is how the fan is reached.
const COMMAND_PATH: &str = "/api/printer/command";
/// Selecting, and reading, a file of the instance's own storage.
const LOCAL_FILE_PATH: &str = "/api/files/local/";
/// Listing every file of every origin, folders and all.
const FILES_PATH: &str = "/api/files?recursive=true";
/// Listing the instance's own storage as it stands, past its caches; the
/// printer's card, which a forced listing of every origin asks the printer to
/// list again, is left alone.
const LOCAL_FILES_AFRESH_PATH: &str = "/api/files/local?force=true";
/// Reading the instance's settings, which is where the scripts it sends around
/// a pause and a resume are kept.
const SETTINGS_PATH: &str = "/api/settings";

/// How much of an instance's own words an error carries.
///
/// `OctoPrint` answers a refusal with one line, but a proxy in front of it can
/// answer a whole page, and an error nobody can read is one nobody acts on.
const DETAIL_LIMIT: usize = 512;

/// The `OctoPrint` adapter: the printer port, spoken to one instance.
#[derive(Debug, Clone)]
pub struct OctoPrintPrinter {
    /// Where the instance is, and what authenticates against it.
    config: OctoPrintConfig,
}

impl OctoPrintPrinter {
    /// The adapter for the instance this configuration names.
    #[must_use]
    pub const fn new(config: OctoPrintConfig) -> Self {
        Self { config }
    }

    /// The configuration this adapter was built from.
    #[must_use]
    pub const fn config(&self) -> &OctoPrintConfig {
        &self.config
    }

    /// Send one request and rule on what came back.
    fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<Vec<u8>, PrinterError> {
        let encoded = body.map(|value| value.to_string());
        let outcome = http::send(
            self.config.endpoint(),
            self.config.api_key(),
            method,
            &self.config.endpoint().path(path),
            encoded.as_deref().map(str::as_bytes),
            self.config.timeout(),
        );
        match outcome {
            Ok(response) => ruled(method, path, response),
            Err(transport) => {
                let error = match transport {
                    Transport::Unreachable(detail) => PrinterError::Unreachable { detail },
                    Transport::Malformed(detail) => PrinterError::Malformed { detail },
                };
                log::warn!(
                    "octoprint {} {path} did not answer: {error}",
                    method.as_str()
                );
                Err(error)
            }
        }
    }

    /// Read the printer, as this adapter's own snapshot.
    ///
    /// A `409` is read against the serial connection: a printer that is
    /// offline or in error is answered as a snapshot of that state, and any
    /// other conflict as the conflict it was.
    fn read_printer(&self) -> Result<PrinterSnapshot, PrinterError> {
        let body = match self.request(Method::Get, PRINTER_PATH, None) {
            Ok(body) => body,
            Err(conflict @ PrinterError::StateConflict { .. }) => {
                return self.read_disconnected().ok_or(conflict);
            }
            Err(error) => return Err(error),
        };
        let payload: PrinterPayload = decode(&body, PRINTER_PATH)?;
        Ok(payload.snapshot(Timestamp::now()))
    }

    /// The snapshot of a printer the serial connection says is offline or in
    /// error, when it says so.
    fn read_disconnected(&self) -> Option<PrinterSnapshot> {
        let body = self.request(Method::Get, CONNECTION_PATH, None).ok()?;
        let payload: ConnectionPayload = decode(&body, CONNECTION_PATH).ok()?;
        payload.disconnected(Timestamp::now())
    }

    /// Send one command of the closed vocabulary, as the request it renders
    /// to: a report as its terminal line, and every move and home through the
    /// print head's own endpoint.
    fn command(&self, command: PrinterCommand) -> Result<(), PrinterError> {
        let (path, body) = match command {
            PrinterCommand::ReportPosition => {
                (COMMAND_PATH, json!({ "commands": [POSITION_REPORT] }))
            }
            PrinterCommand::MoveZ { mm } => (PRINTHEAD_PATH, json!({ "command": "jog", "z": mm })),
            PrinterCommand::MoveXy { x_mm, y_mm } => (
                PRINTHEAD_PATH,
                json!({ "command": "jog", "x": x_mm, "y": y_mm, "absolute": true }),
            ),
            PrinterCommand::Home { axes } => (
                PRINTHEAD_PATH,
                json!({ "command": "home", "axes": match axes {
                    HomeAxes::Xy => &["x", "y"][..],
                    HomeAxes::Z => &["z"][..],
                } }),
            ),
            PrinterCommand::InputShaping(shaping) => (
                COMMAND_PATH,
                crate::convert::input_shaping_body(&shaping).ok_or_else(|| {
                    PrinterError::Refused {
                        status: 400,
                        detail: "input shaping is sent with its type, a frequency above zero \
                                 and a damping from zero to below one, and one of them was \
                                 left out or outside that"
                            .to_owned(),
                    }
                })?,
            ),
        };
        self.request(Method::Post, path, Some(body)).map(|_| ())
    }

    /// Read where the head is: open the push socket, ask for a report, and
    /// take the first position a terminal line after it states, asking again
    /// each [`POSITION_ASK_EVERY`] — a socket only just authenticated may not
    /// be carrying lines yet — until [`POSITION_WAIT`] has passed.
    fn read_head(&self) -> Result<AxisPosition, PrinterError> {
        let stream = crate::push::open(&self.config)?;
        let started = std::time::Instant::now();
        let mut asked: Option<std::time::Instant> = None;
        while started.elapsed() < POSITION_WAIT {
            if asked.is_none_or(|at| at.elapsed() >= POSITION_ASK_EVERY) {
                self.command(PrinterCommand::ReportPosition)?;
                asked = Some(std::time::Instant::now());
            }
            match stream.try_next() {
                Taken::Push(PrinterPush::Log { line }) => {
                    if let Some([x, y, z]) = crate::push::position_of(&line) {
                        return Ok(AxisPosition { x, y, z });
                    }
                }
                Taken::Push(_) => {}
                Taken::Ended => {
                    return Err(PrinterError::Unreachable {
                        detail: "the push socket ended before the position was reported".to_owned(),
                    });
                }
                Taken::Nothing => std::thread::sleep(std::time::Duration::from_millis(20)),
            }
        }
        Err(PrinterError::Unreachable {
            detail: format!(
                "the printer reported no position within {}s of being asked",
                POSITION_WAIT.as_secs()
            ),
        })
    }

    /// Read what the instance sends around a pause and a resume: whether the
    /// script it runs before resuming a print carries the firmware's own
    /// resume, `M602`.
    fn read_pause_scripts(&self) -> Result<PauseScripts, PrinterError> {
        let body = self.request(Method::Get, SETTINGS_PATH, None)?;
        let settings: crate::wire::SettingsPayload = decode(&body, SETTINGS_PATH)?;
        Ok(PauseScripts {
            resume_sends_firmware_resume: settings
                .before_print_resumed()
                .is_some_and(crate::convert::sends_firmware_resume),
        })
    }

    /// Read the job, as this adapter's own snapshot.
    fn read_job(&self) -> Result<JobSnapshot, PrinterError> {
        let body = self.request(Method::Get, JOB_PATH, None)?;
        let payload: JobPayload = decode(&body, JOB_PATH)?;
        Ok(payload.snapshot())
    }

    /// Read one file of the instance's own storage, as `OctoPrint` answers it.
    fn read_file(&self, file_name: &FileName) -> Result<FilePayload, PrinterError> {
        let path = local_file_path(file_name);
        let body = self.request(Method::Get, &path, None)?;
        decode(&body, &path)
    }

    /// Read what the instance knows of one file of its own storage, its
    /// analysis included once there is one.
    ///
    /// `OctoPrint` answers one file's record from a cache it stamps with its
    /// storage's modification time after listing it, and refreshes only when
    /// that time has *grown*. An analysis written between the listing and the
    /// stamp, or within the stamp's own tick of the file system's clock, is
    /// under the stamp and not in the listing, and the record then says the
    /// file has none until something else in the storage changes. No request
    /// for the record gets past that cache, and a forced listing does, so a
    /// record showing no analysis is read again there.
    ///
    /// The record stands when that listing cannot be read or does not name the
    /// file: it is an answer about this file, and says what it knew.
    fn read_facts(&self, file_name: &FileName) -> Result<FileFacts, PrinterError> {
        let recorded = self.read_file(file_name)?.facts().map_err(|detail| {
            malformed(format!("{} answered {detail}", local_file_path(file_name)))
        })?;
        if recorded.filament.is_some() {
            return Ok(recorded);
        }
        Ok(self
            .read_facts_afresh(file_name)
            .ok()
            .flatten()
            .unwrap_or(recorded))
    }

    /// Read one file's facts from a listing the instance makes afresh.
    fn read_facts_afresh(&self, file_name: &FileName) -> Result<Option<FileFacts>, PrinterError> {
        let body = self.request(Method::Get, LOCAL_FILES_AFRESH_PATH, None)?;
        let listing: ListingPayload = decode(&body, LOCAL_FILES_AFRESH_PATH)?;
        listing
            .named(file_name)
            .map_err(|detail| malformed(format!("{LOCAL_FILES_AFRESH_PATH} answered {detail}")))
    }

    /// Read every file of every origin that carries a print tally.
    fn read_printed_files(&self) -> Result<Vec<FileFacts>, PrinterError> {
        let body = self.request(Method::Get, FILES_PATH, None)?;
        let listing: ListingPayload = decode(&body, FILES_PATH)?;
        listing
            .printed()
            .map_err(|detail| malformed(format!("{FILES_PATH} answered {detail}")))
    }

    /// Read the net filament one file's G-code feeds each tool, up to a byte.
    fn read_extruded_to(
        &self,
        file_name: &FileName,
        position_bytes: i64,
    ) -> Result<Vec<ToolFilament>, PrinterError> {
        self.read_gcode_to(file_name, position_bytes)
            .map(|reader| reader.fed())
    }

    /// Read what one file's G-code printed up to a byte.
    fn read_printed_extent(
        &self,
        file_name: &FileName,
        position_bytes: i64,
    ) -> Result<Option<PrintedExtent>, PrinterError> {
        self.read_gcode_to(file_name, position_bytes)
            .map(|reader| reader.extent())
    }

    /// The path one file's download is followed at on the configured
    /// instance.
    fn download_of(&self, file_name: &FileName) -> Result<DownloadPath, PrinterError> {
        let file = self.read_file(file_name)?;
        let link = file.download().cloned();
        // The record is held to what `file_facts` holds it to before its link
        // is followed: a folder, or a record no file could carry, is no file
        // to download.
        file.facts().map_err(|detail| {
            malformed(format!("{} answered {detail}", local_file_path(file_name)))
        })?;
        let link = link.ok_or_else(|| {
            malformed(format!(
                "{} answered no download link for {file_name}",
                local_file_path(file_name)
            ))
        })?;
        let followed = match link {
            DownloadLink::Followable(path) => path,
            DownloadLink::Unfollowable(link) => {
                return Err(malformed(format!(
                    "{link:?} is no download link this port can follow"
                )));
            }
        };
        Ok(followed)
    }

    /// Stream one file's G-code through the reader, up to a byte.
    fn read_gcode_to(
        &self,
        file_name: &FileName,
        position_bytes: i64,
    ) -> Result<ExtrudedTo, PrinterError> {
        let followed = self.download_of(file_name)?;
        let path = followed.as_str();
        let mut reader = Reader(ExtrudedTo::new(position_bytes));
        let outcome = http::stream(
            self.config.endpoint(),
            self.config.api_key(),
            path,
            self.config.timeout(),
            &mut reader,
        );
        match outcome {
            Ok(None) => Ok(reader.0),
            Ok(Some(response)) => ruled(Method::Get, path, response).map(|_| reader.0),
            Err(transport) => {
                let error = match transport {
                    Transport::Unreachable(detail) => PrinterError::Unreachable { detail },
                    Transport::Malformed(detail) => PrinterError::Malformed { detail },
                };
                log::warn!("octoprint GET {path} did not answer: {error}");
                Err(error)
            }
        }
    }

    /// Stream one file's whole G-code into a sink, from its first byte, until
    /// the body ends or the sink has enough.
    ///
    /// The same download [`Self::read_gcode_to`] follows — the file's facts,
    /// then the path of the link they name, sent to the configured instance —
    /// and the same streamed read, so the file is never held whole.
    fn read_whole_gcode(
        &self,
        file_name: &FileName,
        sink: &mut dyn GcodeSink,
    ) -> Result<(), PrinterError> {
        let followed = self.download_of(file_name)?;
        let path = followed.as_str();
        let mut whole = Whole(sink);
        let outcome = http::stream(
            self.config.endpoint(),
            self.config.api_key(),
            path,
            self.config.timeout(),
            &mut whole,
        );
        match outcome {
            Ok(None) => Ok(()),
            Ok(Some(response)) => ruled(Method::Get, path, response).map(|_| ()),
            Err(transport) => {
                let error = match transport {
                    Transport::Unreachable(detail) => PrinterError::Unreachable { detail },
                    Transport::Malformed(detail) => PrinterError::Malformed { detail },
                };
                log::warn!("octoprint GET {path} did not answer: {error}");
                Err(error)
            }
        }
    }

    /// Read the material each tool of one file is sliced for, from the
    /// settings its slicer wrote at its end: the last [`TAIL_BYTES`] of the
    /// download, asked for with a suffix `Range` so the rest never arrives.
    ///
    /// An instance that ignores the range is read only as far as the bound:
    /// a file longer than it is refused rather than downloaded whole.
    // llmlint: ignore-block[invalid_states_unrepresentable] suppressions.toml has the reason.
    fn read_filament_types(
        &self,
        file_name: &FileName,
    ) -> Result<Vec<Option<String>>, PrinterError> {
        // llmlint: ignore-end[invalid_states_unrepresentable]
        let followed = self.download_of(file_name)?;
        let path = followed.as_str();
        let mut tail = TailReader(Tail::new(TAIL_BYTES));
        let answered = http::stream_tail(
            self.config.endpoint(),
            self.config.api_key(),
            path,
            TAIL_BYTES,
            self.config.timeout(),
            &mut tail,
        );
        let tailed = answered.map_err(|transport| {
            let error = match transport {
                Transport::Unreachable(detail) => PrinterError::Unreachable { detail },
                Transport::Malformed(detail) => PrinterError::Malformed { detail },
            };
            log::warn!("octoprint GET {path} did not answer: {error}");
            error
        })?;
        let starts_mid_line = match tailed {
            Tailed::Refused(response) => {
                return ruled(Method::Get, path, response).map(|_| Vec::new());
            }
            _ if tail.0.overflowed() => {
                return Err(malformed(format!(
                    "{path} answered more than the last {TAIL_BYTES} bytes it was asked for"
                )));
            }
            Tailed::Whole => false,
            Tailed::Partial { from, total } => {
                let arrived = u64::try_from(tail.0.bytes().len()).unwrap_or(u64::MAX);
                if total - from != arrived {
                    return Err(malformed(format!(
                        "{path} answered {arrived} bytes of a range it said is {} long",
                        total - from
                    )));
                }
                // A tail that does not begin at the file's first byte may
                // begin part-way through a line.
                from > 0
            }
        };
        Ok(filament_types_in(tail.0.bytes(), starts_mid_line))
    }

    /// Select the named file, then start it.
    fn start_file(&self, file_name: &FileName) -> Result<(), PrinterError> {
        let path = local_file_path(file_name);
        self.request(
            Method::Post,
            &path,
            Some(json!({ "command": "select", "print": false })),
        )?;
        self.request(
            Method::Post,
            JOB_COMMAND_PATH,
            Some(json!({ "command": "start" })),
        )
        .map(|_| ())
    }

    /// Ask the job endpoint for one of the four things it does.
    /// Pause the job, once the instance has begun to send it.
    ///
    /// A pause asked of a job `OctoPrint` is still starting is accepted and
    /// then lost: its move to `Printing` overwrites `Pausing`, and the print
    /// runs on. So while the instance's own job state is `Starting` this waits,
    /// for as long as [`STARTING_WAIT`], and refuses rather than send a pause
    /// that would be dropped. The read is only that guard: a job state that
    /// cannot be read is no reason to withhold the pause, whose own answer
    /// says whether the instance took it.
    fn pause_job(&self) -> Result<(), PrinterError> {
        let asked = std::time::Instant::now();
        while self.job_is_starting() {
            if asked.elapsed() >= STARTING_WAIT {
                let error = PrinterError::StateConflict {
                    detail: format!(
                        "the job was still starting after {STARTING_WAIT:?}, and a pause asked \
                         of a job still starting is one OctoPrint drops"
                    ),
                };
                log::warn!("octoprint will not pause: {error}");
                return Err(error);
            }
            std::thread::sleep(STARTING_ASK_EVERY);
        }
        self.job_command(json!({ "command": "pause", "action": "pause" }))
    }

    /// Whether the instance says the job is still starting; not, when it says
    /// nothing this port can read.
    fn job_is_starting(&self) -> bool {
        self.request(Method::Get, JOB_PATH, None)
            .and_then(|body| decode::<JobPayload>(&body, JOB_PATH))
            .is_ok_and(|payload| payload.is_starting())
    }

    fn job_command(&self, body: serde_json::Value) -> Result<(), PrinterError> {
        self.request(Method::Post, JOB_COMMAND_PATH, Some(body))
            .map(|_| ())
    }

    /// Send the fan command set's one member, carrying a duty and nothing else.
    fn command_fan(&self, percent: f64) -> Result<(), PrinterError> {
        if self.config.fan() == FanSupport::Absent {
            let error = PrinterError::Unsupported {
                adjustable: Adjustable::Fan,
            };
            log::warn!("octoprint will not command the fan: {error}");
            return Err(error);
        }
        let mut parameters = serde_json::Map::new();
        parameters.insert(
            FAN_PWM_PARAMETER.to_owned(),
            json!(fan_pwm_of_percent(percent)),
        );
        self.request(
            Method::Post,
            COMMAND_PATH,
            Some(json!({ "command": FAN_SET_COMMAND, "parameters": parameters })),
        )
        .map(|_| ())
    }

    /// Send the chamber fans' command: one of this crate's own two, the held
    /// speed carrying a duty and nothing else.
    fn command_chamber_fan(&self, mode: ChamberFanMode) -> Result<(), PrinterError> {
        let body = match mode {
            ChamberFanMode::Automatic => json!({ "command": CHAMBER_FAN_AUTOMATIC_COMMAND }),
            ChamberFanMode::Percent { percent } => {
                let mut parameters = serde_json::Map::new();
                parameters.insert(
                    FAN_PWM_PARAMETER.to_owned(),
                    json!(fan_pwm_of_percent(percent)),
                );
                json!({ "command": CHAMBER_FAN_SET_COMMAND, "parameters": parameters })
            }
        };
        self.request(Method::Post, COMMAND_PATH, Some(body))
            .map(|_| ())
    }
}

/// The one line sent as a line: asking where the head is.
const POSITION_REPORT: &str = "M114";

/// How long a position read waits for the printer to report one.
const POSITION_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// How often a position read asks again while nothing has answered.
const POSITION_ASK_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// How long a pause waits for a job the instance is still starting to begin.
const STARTING_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// How often a pause asks again whether the job has begun.
const STARTING_ASK_EVERY: std::time::Duration = std::time::Duration::from_millis(200);

/// The G-code reader, as the sink a download is streamed into.
struct Reader(ExtrudedTo);

/// A caller's G-code sink, as the sink a whole download is streamed into.
struct Whole<'a>(&'a mut dyn GcodeSink);

impl Sink for Whole<'_> {
    fn take(&mut self, bytes: &[u8]) -> ControlFlow<()> {
        self.0.take(bytes)
    }

    fn end(&mut self) {}
}

/// A file's tail, as the sink its ranged download is streamed into.
struct TailReader(Tail);

impl Sink for TailReader {
    fn take(&mut self, bytes: &[u8]) -> ControlFlow<()> {
        self.0.take(bytes)
    }

    fn end(&mut self) {}
}

impl Sink for Reader {
    fn take(&mut self, bytes: &[u8]) -> ControlFlow<()> {
        self.0.take(bytes)
    }

    fn end(&mut self) {
        self.0.end();
    }
}

/// The path one file of the instance's own storage is read and selected at.
fn local_file_path(file_name: &FileName) -> String {
    format!("{LOCAL_FILE_PATH}{}", encode_segment(file_name.as_str()))
}

/// A malformed answer, logged.
fn malformed(detail: String) -> PrinterError {
    let error = PrinterError::Malformed { detail };
    log::warn!("octoprint {error}");
    error
}

/// What one status means, in the vocabulary the layer above acts on.
fn ruled(method: Method, path: &str, response: Response) -> Result<Vec<u8>, PrinterError> {
    let status = response.status;
    log::debug!("octoprint {} {path} answered {status}", method.as_str());
    if (200..300).contains(&status) {
        return Ok(response.body);
    }
    let detail = detail_of(&response);
    let error = match status {
        401 | 403 => PrinterError::Unauthorized { detail },
        409 => PrinterError::StateConflict { detail },
        _ => PrinterError::Refused { status, detail },
    };
    log::warn!("octoprint {} {path} refused: {error}", method.as_str());
    Err(error)
}

/// One `OctoPrint` body, as the payload this adapter reads it into.
fn decode<T: serde::de::DeserializeOwned>(body: &[u8], path: &str) -> Result<T, PrinterError> {
    serde_json::from_slice(body).map_err(|error| {
        malformed(format!(
            "{path} answered something this port could not read: {error}"
        ))
    })
}

/// What the instance said, bounded so an error stays legible.
fn detail_of(response: &Response) -> String {
    let text = response.text();
    match text.char_indices().nth(DETAIL_LIMIT) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text,
    }
}

/// One path segment, with everything outside the unreserved set escaped.
///
/// `FileName` already refuses a separator and a NUL, so this is not what keeps a
/// name inside its segment; it is what keeps a name that is legal as a name from
/// changing the request it lands in.
fn encode_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            write!(encoded, "%{byte:02X}").expect("a String never fails to be written to");
        }
    }
    encoded
}

impl PrinterPort for OctoPrintPrinter {
    fn snapshot(&self) -> BoxFuture<'_, Result<PrinterSnapshot, PrinterError>> {
        Box::pin(async move { self.read_printer() })
    }

    fn job(&self) -> BoxFuture<'_, Result<JobSnapshot, PrinterError>> {
        Box::pin(async move { self.read_job() })
    }

    fn start(&self, file_name: FileName) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move { self.start_file(&file_name) })
    }

    fn pause(&self) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move { self.pause_job() })
    }

    fn resume(&self) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move { self.job_command(json!({ "command": "pause", "action": "resume" })) })
    }

    fn cancel(&self) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move { self.job_command(json!({ "command": "cancel" })) })
    }

    fn set_feedrate_factor(&self, factor: f64) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move {
            self.request(
                Method::Post,
                PRINTHEAD_PATH,
                Some(json!({
                    "command": "feedrate",
                    "factor": percent_of_multiplier(factor),
                })),
            )
            .map(|_| ())
        })
    }

    fn set_flowrate_factor(&self, factor: f64) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move {
            self.request(
                Method::Post,
                TOOL_PATH,
                Some(json!({
                    "command": "flowrate",
                    "factor": percent_of_multiplier(factor),
                })),
            )
            .map(|_| ())
        })
    }

    fn set_tool_target_c(
        &self,
        tool: i64,
        target_c: f64,
    ) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move {
            let mut targets = serde_json::Map::new();
            targets.insert(format!("{TOOL_PREFIX}{tool}"), json!(target_c));
            self.request(
                Method::Post,
                TOOL_PATH,
                Some(json!({ "command": "target", "targets": targets })),
            )
            .map(|_| ())
        })
    }

    fn set_bed_target_c(&self, target_c: f64) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move {
            self.request(
                Method::Post,
                BED_PATH,
                Some(json!({ "command": "target", "target": target_c })),
            )
            .map(|_| ())
        })
    }

    fn set_fan_percent(&self, percent: f64) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move { self.command_fan(percent) })
    }

    fn set_chamber_target_c(&self, target_c: f64) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move {
            self.request(
                Method::Post,
                CHAMBER_PATH,
                Some(json!({ "command": "target", "target": target_c })),
            )
            .map(|_| ())
        })
    }

    fn set_chamber_fan(&self, mode: ChamberFanMode) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move { self.command_chamber_fan(mode) })
    }

    fn file_facts(&self, file_name: FileName) -> BoxFuture<'_, Result<FileFacts, PrinterError>> {
        Box::pin(async move { self.read_facts(&file_name) })
    }

    // llmlint: ignore-block[invalid_states_unrepresentable] suppressions.toml has the reason.
    fn filament_types(
        &self,
        file_name: FileName,
    ) -> BoxFuture<'_, Result<Vec<Option<String>>, PrinterError>> {
        // llmlint: ignore-end[invalid_states_unrepresentable]
        Box::pin(async move { self.read_filament_types(&file_name) })
    }

    fn printed_files(&self) -> BoxFuture<'_, Result<Vec<FileFacts>, PrinterError>> {
        Box::pin(async move { self.read_printed_files() })
    }

    fn extruded_to(
        &self,
        file_name: FileName,
        position_bytes: i64,
    ) -> BoxFuture<'_, Result<Vec<ToolFilament>, PrinterError>> {
        Box::pin(async move { self.read_extruded_to(&file_name, position_bytes) })
    }

    fn printed_extent(
        &self,
        file_name: FileName,
        position_bytes: i64,
    ) -> BoxFuture<'_, Result<Option<PrintedExtent>, PrinterError>> {
        Box::pin(async move { self.read_printed_extent(&file_name, position_bytes) })
    }

    fn read_gcode<'a>(
        &'a self,
        file_name: FileName,
        sink: &'a mut dyn GcodeSink,
    ) -> BoxFuture<'a, Result<(), PrinterError>> {
        Box::pin(async move { self.read_whole_gcode(&file_name, sink) })
    }

    fn read_position(&self) -> BoxFuture<'_, Result<AxisPosition, PrinterError>> {
        Box::pin(async move { self.read_head() })
    }

    fn push_events(&self) -> BoxFuture<'_, Result<BoxStream<'static, PrinterPush>, PrinterError>> {
        Box::pin(async move {
            crate::push::open(&self.config)
                .map(|stream| Box::pin(stream) as BoxStream<'static, PrinterPush>)
        })
    }

    fn pause_scripts(&self) -> BoxFuture<'_, Result<PauseScripts, PrinterError>> {
        Box::pin(async move { self.read_pause_scripts() })
    }

    fn send_command(&self, command: PrinterCommand) -> BoxFuture<'_, Result<(), PrinterError>> {
        Box::pin(async move { self.command(command) })
    }
}
