//! A print the printer stopped by itself, waiting at its own screen.
//!
//! At an extruder stall, Prusa's firmware runs its own recovery: it prints that
//! the stall was detected, parks the head, lowers the bed and waits at its
//! screen for a person to purge and press Continue, saying it is busy every
//! few seconds while it waits. It asks its host for no pause, so `OctoPrint`
//! goes on saying `Printing`, and a pause asked of `OctoPrint` then stays
//! queued until the person continues — and stops the print again. So the stop
//! is read from what the printer says ([`TerminalFact`]), recorded at once, and
//! nothing pauses the print on top of it.
//!
//! # Reached
//!
//! A stop is reached by an extruder stall, by a filament change the print's
//! G-code does not plan (the unplanned `filament_change_signalled` the ledger
//! already writes, raised here as the same kind of stop), or by the firmware
//! asking its host for a pause nobody here asked for and the file does not
//! plan there. Each writes one [`PrinterStopReachedPayload`] per stop, naming
//! the layer and its height from the print's own plan at the job's position —
//! both read from that one layer — the nozzle's target, and what to do at the
//! printer's screen. A stall said again, or any busy line or position report
//! while it waits, writes nothing. A stop the file plans is
//! [`crate::planned`]'s and is never one of these.
//!
//! # While it waits
//!
//! The print is given no timed supervision turn: an alert, and everything else
//! that reaches the agent, still does. A pause and every adjustment, from any
//! actor, are refused [`RejectionReason::PrinterStopWaiting`]; a cancel is not.
//! What a resume may do depends on what holds the print
//! ([`PrinterStopHolder`]): while the printer's own screen does, an operator's
//! approved resume is refused [`RejectionReason::ContinueAtPrinter`] naming the
//! steps there, because the firmware waits inside its own command and a resume
//! or a heat sent now would only queue behind it; while `OctoPrint` says
//! `Paused` — a pause already queued as the printer stopped, which the firmware
//! runs right after Continue — an operator's approved resume is sent, and is
//! the one action besides a cancel that is, and one without the person's
//! approval (`user_approved`) is refused [`RejectionReason::ResumeNotApproved`].
//! The agent's resume is refused as it always is. While `OctoPrint` is still
//! pausing or resuming, nothing is sent: a resume is answered
//! [`RejectionReason::ContinueAtPrinter`] while the printer's screen holds a
//! stop, and [`RejectionReason::PauseStateChanging`] otherwise, and a pause
//! asked while it is pausing or paused is refused
//! [`RejectionReason::PauseAlreadyPending`], stop or no stop.
//!
//! printobserver sends no heat in any of this. Read from Prusa's firmware
//! 6.8.1 source (`marlin_server.cpp`, `pause.cpp`, `safety_timer.cpp`): leaving
//! the stall screen, and resuming the firmware's own pause, both set the
//! nozzle back to the target it had, even after the heater timeout, and wait
//! for it before the head moves.
//!
//! At 10 and at 25 minutes one [`PrinterStopWaitingPayload`] reminds the
//! person, the second warning that the printer switches its nozzle heater off
//! after about 30 minutes without activity. No line announces that timeout,
//! and a person may switch the heater off too, so the nozzle heater is read as
//! off only while a stop is open and the printer reports tool 0's target at
//! 0 C, and then every message saying what to do at the printer starts with
//! clearing the heater message and letting the nozzle warm up.
//!
//! # Ended
//!
//! A stop ends when the job's file position moves on from where it stood, or
//! the print ends, and writes one [`PrinterStopEndedPayload`]; one that moved
//! on is the stop's resume too, recorded by [`crate::resumes`] unless a resume
//! sent here already was. The host had
//! already sent a few lines as the printer stopped, and those move the
//! position on without the print moving: so, as at a planned change, a
//! position is one the job stood at only once a read a whole printer poll
//! later still finds it there, and only a move on from such a position, with
//! the job not paused, ends the stop. A position more than
//! [`PLANNED_CHANGE_REACH_BYTES`] past where the stop was first read has moved
//! on whatever was read between, which is all a restarted server has to go
//! on. Neither a busy line, a position report, the nozzle warming up, nor
//! `OctoPrint` going to `Paused` or back to `Printing` ends a stop.
//!
//! # What is remembered
//!
//! The history is the record. This supervisor keeps a copy of each print's
//! open stop, read back for every open print as the server starts
//! ([`Supervisor::restore_printer_stops`]): the reminders already sent, and
//! whether the heater was seen off, so a restarted server sends only the
//! reminders not yet sent and still records the stop's end.

use std::collections::BTreeMap;
use std::sync::{MutexGuard, PoisonError};
use std::time::Duration;

use printobserver_printer_api::{
    JobSnapshot, PauseTransition, PrinterSnapshot, PrinterState, TerminalFact,
};
use printobserver_types::{EventBody, EventId, EventKind, EventPayload, PrintId, Timestamp};

use crate::clock::seconds_between;
use crate::error::CoreError;
use crate::gcode_index::PLANNED_CHANGE_REACH_BYTES;
use crate::kinds::{
    PrinterStop, PrinterStopCause, PrinterStopEndedPayload, PrinterStopHolder,
    PrinterStopReachedPayload, PrinterStopWaitingPayload,
};
use crate::planned::position_of;
use crate::records::RejectionReason;
use crate::records::{ActionKind, ActorClass, PolicyDecision, PrintAction, PrintRecord};
use crate::resumes::Over;
use crate::store::{HistoryQuery, MAX_HISTORY_LIMIT};
use crate::supervisor::Supervisor;

/// When each reminder is due, counted from the stop: the first at 10 minutes
/// and the second at 25, both before the printer's own 30-minute heater
/// timeout.
pub const REMINDERS: [Duration; 2] = [Duration::from_secs(10 * 60), Duration::from_secs(25 * 60)];

/// The actions a printer stop refuses, whoever asks: a pause and every
/// adjustment. A resume has rules of its own, and a cancel is never refused.
pub const REFUSED_WHILE_STOPPED: [ActionKind; 8] = [
    ActionKind::Pause,
    ActionKind::SetFeedrateFactor,
    ActionKind::SetFlowrateFactor,
    ActionKind::SetToolTargetC,
    ActionKind::SetBedTargetC,
    ActionKind::SetFanPercent,
    ActionKind::RestoreChamber,
    ActionKind::SetChamberFan,
];

/// One print's open stop, as this supervisor holds it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OpenStop {
    /// The stop's `printer_stop_reached` event.
    event_id: EventId,
    /// What that event recorded.
    reached: PrinterStopReachedPayload,
    /// When it was recorded.
    since: Timestamp,
    /// How many reminders have been sent.
    reminders: u32,
    /// What the printer's reads of tool 0's target have said of the nozzle
    /// heater during the stop.
    heater: NozzleHeater,
    /// Where the job was first read during the stop.
    anchor: Option<u64>,
    /// Where it has stood since, when it was read there.
    stand: Option<Stand>,
}

/// The nozzle heater over one stop, as the printer's reads of tool 0's target
/// have found it: a target at 0 C is the heater off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NozzleHeater {
    /// No read during the stop has found it off.
    NeverOff,
    /// The last read found it off.
    Off,
    /// A read found it off, and a later one found it on again.
    BackOn,
}

impl NozzleHeater {
    /// The heater at a stop's start: off when the target read then was 0 C.
    fn at_start(target_c: Option<f64>) -> Self {
        Self::NeverOff.read(target_c.is_some_and(|target| target <= 0.0))
    }

    /// The heater after one more read, which found it `off` or not.
    const fn read(self, off: bool) -> Self {
        match (self, off) {
            (_, true) => Self::Off,
            (Self::NeverOff, false) => Self::NeverOff,
            (Self::Off | Self::BackOn, false) => Self::BackOn,
        }
    }

    /// Whether the last read found it off.
    const fn off(self) -> bool {
        matches!(self, Self::Off)
    }

    /// Whether any read during the stop found it off.
    const fn was_off(self) -> bool {
        !matches!(self, Self::NeverOff)
    }
}

/// How a stop ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopEnd {
    /// The job moved on from where the printer stopped it.
    Moving,
    /// The print ended while the printer was stopped.
    PrintEnded,
}

/// Where a stopped job has stood.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stand {
    /// The file position.
    at: u64,
    /// When it was first read there, on the clock nothing steps.
    since: Duration,
    /// Whether a read a whole printer poll after `since` found it still there.
    still: bool,
}

impl OpenStop {
    /// The refusal a pause or an adjustment is answered while it waits.
    const fn refusal(&self) -> RejectionReason {
        RejectionReason::PrinterStopWaiting {
            stop_event_id: self.event_id,
            cause: self.reached.cause,
            since: self.since,
        }
    }
}

/// A pause asked here and taken, by how far a read has followed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PauseAsked {
    /// Sent, and no read has found the job pausing or paused since.
    Sent,
    /// A read has found the job pausing or paused, so a read finding it
    /// printing again is the pause over.
    Holding,
}

/// The cause, in the words a message names it by.
#[must_use]
pub fn cause_words(cause: PrinterStopCause) -> &'static str {
    match cause {
        PrinterStopCause::ExtruderStall => "its extruder motor stalled",
        PrinterStopCause::FilamentRequest => "it asked for a filament change",
        PrinterStopCause::PrinterRequest => "it paused the print",
    }
}

/// Where in the print a stop was, as a message names it: a layer and its Z
/// are one pair, read from the same layer, so either alone names nothing.
fn place(layer: Option<u32>, z_mm: Option<f64>) -> String {
    layer.zip(z_mm).map_or_else(String::new, |(layer, z_mm)| {
        format!(" at layer {layer} (Z {z_mm:.2} mm)")
    })
}

/// What happened, in a clause.
fn what_happened(reached: &PrinterStopReachedPayload) -> String {
    format!(
        "{}{}",
        cause_words(reached.cause),
        place(reached.layer, reached.z_mm)
    )
}

/// What to do at the printer's screen, in order, as a sentence: starting with
/// the heater message when the nozzle heater is off, because purging comes
/// only once the nozzle is warm.
fn steps(cause: PrinterStopCause, heater_off: bool) -> String {
    let rest = match cause {
        PrinterStopCause::ExtruderStall => {
            "purge there until plastic flows cleanly, clear the strings off the part, then press \
             Continue."
        }
        PrinterStopCause::FilamentRequest => {
            "load the filament it asks for and purge until plastic flows cleanly, clear the \
             strings off the part, then press Continue."
        }
        PrinterStopCause::PrinterRequest => {
            "do what its screen asks, purge until plastic flows cleanly, clear the strings off \
             the part, then press Continue."
        }
    };
    if heater_off {
        format!(
            "Clear the heater message on the printer's screen and let the nozzle warm up, then \
             {rest}"
        )
    } else {
        capitalised(rest)
    }
}

fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// Only that the heater is off, never why: no serial line announces the
/// printer's heater timeout, and a person can switch the heater off too.
const fn heater_note(heater_off: bool) -> &'static str {
    if heater_off {
        "The nozzle heater is off. "
    } else {
        ""
    }
}

/// A wait, in the words a person reads it in.
pub(crate) fn waited_words(waited_s: i64) -> String {
    let unit = |count: i64, one: &str| {
        if count == 1 {
            format!("1 {one}")
        } else {
            format!("{count} {one}s")
        }
    };
    let waited_s = waited_s.max(0);
    if waited_s < 60 {
        return unit(waited_s, "second");
    }
    let minutes = waited_s / 60;
    if minutes < 60 {
        return unit(minutes, "minute");
    }
    match minutes % 60 {
        0 => unit(minutes / 60, "hour"),
        left => format!("{} {}", unit(minutes / 60, "hour"), unit(left, "minute")),
    }
}

/// The message a stop is recorded with.
fn reached_message(reached: &PrinterStopReachedPayload, heater_off: bool) -> String {
    let parked = match reached.cause {
        PrinterStopCause::ExtruderStall => "It is parked and waiting at its screen.",
        PrinterStopCause::FilamentRequest | PrinterStopCause::PrinterRequest => {
            "It is waiting at its screen."
        }
    };
    format!(
        "The printer stopped itself: {}. {parked} {}{}",
        what_happened(reached),
        heater_note(heater_off),
        steps(reached.cause, heater_off)
    )
}

/// The message one reminder is sent with.
fn reminder_message(
    reached: &PrinterStopReachedPayload,
    reminder: u32,
    waited_s: i64,
    heater_off: bool,
) -> String {
    let mut message = format!(
        "The printer has waited at its screen for {} since {}. {}{}",
        waited_words(waited_s),
        what_happened(reached),
        heater_note(heater_off),
        steps(reached.cause, heater_off)
    );
    if reminder >= 2 {
        message.push_str(
            " After about 30 minutes without activity the printer switches its nozzle heater \
             off, and a long stop leaves a mark on the part.",
        );
    }
    message
}

/// The message a stop's end is recorded with.
fn ended_message(waited_s: i64, heater: NozzleHeater, end: StopEnd) -> String {
    let heater = if heater.was_off() {
        "; its nozzle heater was off during the stop"
    } else {
        ""
    };
    match end {
        StopEnd::Moving => format!(
            "The print is moving again after the printer waited {}{heater}.",
            waited_words(waited_s)
        ),
        StopEnd::PrintEnded => format!(
            "The print ended while the printer was stopped, after it had waited {}{heater}.",
            waited_words(waited_s)
        ),
    }
}

/// What a resume refused at the printer's screen says to do there.
fn continue_message(cause: PrinterStopCause, heater_off: bool) -> String {
    let steps = steps(cause, heater_off);
    format!(
        "The printer is holding the print at its own screen, so a resume sent from here would \
         only queue behind it. At the printer: {}{} On Continue it heats its nozzle back up by \
         itself before it moves.",
        steps
            .chars()
            .next()
            .map_or_else(String::new, |first| { first.to_lowercase().collect() }),
        steps.chars().skip(1).collect::<String>()
    )
}

/// What a resume asked while `OctoPrint` is part-way into or out of a pause
/// is answered with.
fn changing_message(state: PauseTransition) -> String {
    match state {
        PauseTransition::Pausing => "OctoPrint is still pausing the print, and nothing was \
             sent: wait until it says Paused, then resume it."
            .to_owned(),
        PauseTransition::Resuming => "OctoPrint is already resuming the print, so it is \
             carrying on, and nothing was sent."
            .to_owned(),
    }
}

/// Tool 0's target, as a printer read reports it.
fn nozzle_target(printer: &PrinterSnapshot) -> Option<f64> {
    printer
        .tools
        .first()
        .and_then(|tool| tool.target_c.as_ref())
        .map(printobserver_types::Reported::value)
}

/// Tool 0's reading, as a printer read reports it.
fn nozzle_reading(printer: &PrinterSnapshot) -> Option<f64> {
    printer
        .tools
        .first()
        .and_then(|tool| tool.actual_c.as_ref())
        .map(printobserver_types::Reported::value)
}

/// What holds a stopped print, by the state `OctoPrint` reports its job in.
fn holder_of(job: Option<&JobSnapshot>) -> PrinterStopHolder {
    if job.is_some_and(|job| job.state == PrinterState::Paused) {
        PrinterStopHolder::Octoprint
    } else {
        PrinterStopHolder::PrinterScreen
    }
}

/// One print's open stop as its history records it, oldest first.
fn open_stop_of(history: &[EventRecord]) -> Option<OpenStop> {
    let mut open: Option<OpenStop> = None;
    for event in history {
        if let Some(Ok(reached)) = event.payload_as::<PrinterStopReachedPayload>() {
            open = Some(OpenStop {
                event_id: event.id,
                heater: NozzleHeater::at_start(reached.nozzle_target_c),
                reached,
                since: event.received_at,
                reminders: 0,
                anchor: None,
                stand: None,
            });
        } else if let Some(Ok(waiting)) = event.payload_as::<PrinterStopWaitingPayload>() {
            if let Some(stop) = open
                .as_mut()
                .filter(|stop| stop.event_id == waiting.stop_event_id)
            {
                stop.reminders = stop.reminders.max(waiting.reminder);
                stop.heater = stop.heater.read(waiting.nozzle_heater_off);
            }
        } else if let Some(Ok(ended)) = event.payload_as::<PrinterStopEndedPayload>()
            && open
                .as_ref()
                .is_some_and(|stop| stop.event_id == ended.stop_event_id)
        {
            open = None;
        }
    }
    open
}

use printobserver_types::EventRecord;

impl Supervisor {
    /// The open stops, held for one read or write.
    fn printer_stops(&self) -> MutexGuard<'_, BTreeMap<PrintId, OpenStop>> {
        self.printer_stops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The pauses asked here and taken, held for one read or write.
    fn pauses_asked(&self) -> MutexGuard<'_, BTreeMap<PrintId, PauseAsked>> {
        self.pauses_asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a print has a printer stop open.
    pub(crate) fn printer_stop_open(&self, print_id: PrintId) -> bool {
        self.printer_stops().contains_key(&print_id)
    }

    /// The printer stop one print waits at, as the status read and the
    /// supervision context state it: what holds it is read off the job, and
    /// whether the nozzle heater is off off the printer when it was read.
    #[must_use]
    pub fn printer_stop(
        &self,
        print_id: PrintId,
        printer: Option<&PrinterSnapshot>,
        job: Option<&JobSnapshot>,
    ) -> Option<PrinterStop> {
        let stops = self.printer_stops();
        let stop = stops.get(&print_id)?;
        let heater_off = printer
            .and_then(nozzle_target)
            .map_or(stop.heater.off(), |target| target <= 0.0);
        Some(PrinterStop {
            cause: stop.reached.cause,
            since: stop.since,
            held_by: holder_of(job),
            nozzle_heater_off: heater_off,
        })
    }

    /// What a check before a resume reads of one print's open stop, with what
    /// holds it by the job's state.
    pub(crate) fn stop_facts(
        &self,
        print_id: PrintId,
        job: Option<&JobSnapshot>,
    ) -> Option<crate::resume_restore::StopFacts> {
        let stops = self.printer_stops();
        let stop = stops.get(&print_id)?;
        Some(crate::resume_restore::StopFacts {
            cause: stop.reached.cause,
            since: stop.since,
            holder: holder_of(job),
            nozzle_target_c: stop.reached.nozzle_target_c,
        })
    }

    /// Note a pause asked here that went through: a pause the firmware asks
    /// for after it is that pause, not one of its own.
    pub(crate) fn note_pause_asked(&self, print_id: PrintId) {
        self.pauses_asked().insert(print_id, PauseAsked::Sent);
    }

    /// Note a resume or a cancel that went through: no pause asked here is
    /// holding the print any more.
    pub(crate) fn forget_pause_asked(&self, print_id: PrintId) {
        self.pauses_asked().remove(&print_id);
    }

    /// Follow a pause asked here against one read of its job: once it has been
    /// read pausing or paused, a read finding it printing again is the pause
    /// over, however it was resumed.
    fn follow_pause_asked(&self, print_id: PrintId, job: &JobSnapshot) {
        let mut asked = self.pauses_asked();
        let Some(held) = asked.get_mut(&print_id) else {
            return;
        };
        let pausing = job.state == PrinterState::Paused
            || job.pause_transition == Some(PauseTransition::Pausing);
        if pausing {
            *held = PauseAsked::Holding;
        } else if *held == PauseAsked::Holding
            && job.state == PrinterState::Printing
            && job.pause_transition.is_none()
        {
            asked.remove(&print_id);
        }
    }

    /// What one terminal fact the printer pushed means for the print running
    /// now: an extruder stall is a stop, and so is a pause the firmware asks
    /// for that nobody here asked for. A temperature report and a chamber
    /// command are the chamber's ([`crate::chamber`]), and a position the
    /// bed's ([`crate::bed`]). Every other fact — a resume it asks for, a busy
    /// line — changes nothing a stop holds.
    ///
    /// # Errors
    ///
    /// The store's own error when the running print could not be read or the
    /// stop could not be recorded.
    pub(crate) async fn note_terminal_fact(&self, fact: TerminalFact) -> Result<(), CoreError> {
        let cause = match fact {
            TerminalFact::ExtruderStall => PrinterStopCause::ExtruderStall,
            TerminalFact::PauseRequested => PrinterStopCause::PrinterRequest,
            TerminalFact::Temperatures(report) => return self.note_temperatures(report).await,
            TerminalFact::Chamber { command, sent } => {
                return self.note_chamber_command(command, sent).await;
            }
            TerminalFact::ResumeRequested => {
                if let Some(print) = self.running_print().await? {
                    self.note_printer_asked_resume(print.id);
                }
                return Ok(());
            }
            TerminalFact::Setting { command, sent } => {
                if let (printobserver_printer_api::SettingCommand::Speed { percent }, true) = (
                    &command,
                    sent == printobserver_printer_api::CommandSent::Sent,
                ) {
                    self.note_speed_on_terminal(*percent).await?;
                }
                return self.note_setting_command(command, sent).await;
            }
            TerminalFact::FirmwarePauseSent => {
                if let Some(print) = self.running_print().await? {
                    self.note_firmware_pause_sent(print.id);
                }
                return Ok(());
            }
            TerminalFact::FirmwareResumeSent => {
                if let Some(print) = self.running_print().await? {
                    self.note_firmware_resume_sent(print.id);
                }
                return Ok(());
            }
            TerminalFact::Position(position) => {
                self.note_position(position);
                return Ok(());
            }
            TerminalFact::Busy => return Ok(()),
        };
        let Some(print) = self.running_print().await? else {
            return Ok(());
        };
        // A firmware answering the pause its host sent it is that pause, not
        // one of its own.
        if cause == PrinterStopCause::PrinterRequest
            && (self.note_firmware_answered(print.id)
                || self.pauses_asked().contains_key(&print.id))
        {
            return Ok(());
        }
        let job = self.read_job().await.ok();
        self.raise_printer_stop(&print, cause, job.as_ref()).await
    }

    /// Record a print stopped by the printer itself, once per stop: nothing
    /// for a print already stopped, waiting at a planned change, or — for a
    /// pause the firmware asked for — standing at a change its file plans.
    ///
    /// # Errors
    ///
    /// The store's own error when the stop could not be recorded.
    pub(crate) async fn raise_printer_stop(
        &self,
        print: &PrintRecord,
        cause: PrinterStopCause,
        job: Option<&JobSnapshot>,
    ) -> Result<(), CoreError> {
        if print.ended_at.is_some() || self.printer_stop_open(print.id) {
            return Ok(());
        }
        if !self.stop_raising().insert(print.id) {
            return Ok(());
        }
        let raised = self.record_printer_stop(print, cause, job).await;
        self.stop_raising().remove(&print.id);
        raised
    }

    /// The prints a stop is being recorded for now.
    fn stop_raising(&self) -> MutexGuard<'_, std::collections::BTreeSet<PrintId>> {
        self.stop_raising
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Record one stop, unless what it is says it is not a printer stop.
    async fn record_printer_stop(
        &self,
        print: &PrintRecord,
        cause: PrinterStopCause,
        job: Option<&JobSnapshot>,
    ) -> Result<(), CoreError> {
        if self.planned_change_waiting(print.id).await?.is_some() {
            return Ok(());
        }
        let position = job.and_then(|job| position_of(print, job));
        let index = match position {
            Some(_) => self.print_gcode_index(print.id).await,
            None => None,
        };
        if cause == PrinterStopCause::PrinterRequest
            && let (Some(index), Some(position)) = (&index, position)
            && index.change_waiting_at(position).is_some()
        {
            return Ok(());
        }
        let plan = index
            .as_ref()
            .zip(position)
            .map(|(index, position)| index.plan_at(i64::try_from(position).unwrap_or(i64::MAX)));
        let printer = self.read_snapshot().await.ok();
        let nozzle_target_c = printer.as_ref().and_then(nozzle_target);
        let heater = NozzleHeater::at_start(nozzle_target_c);
        // The layer and its Z are one pair, read from the same layer: a plan
        // that knows one without the other names neither.
        let layer_z = plan.as_ref().and_then(|plan| {
            let layer = plan.layer.and_then(|layer| u32::try_from(layer).ok())?;
            plan.z_mm.map(|z_mm| (layer, z_mm))
        });
        let mut reached = PrinterStopReachedPayload {
            cause,
            layer: layer_z.map(|(layer, _)| layer),
            z_mm: layer_z.map(|(_, z_mm)| z_mm),
            nozzle_target_c,
            message: String::new(),
        };
        reached.message = reached_message(&reached, heater.off());
        let event = self
            .append_system_event(print.id, EventBody::of(&reached)?)
            .await?;
        self.note_held(
            print.id,
            Some(Over::printer_stop(&what_happened(&reached), event.id)),
            true,
        );
        self.printer_stops().insert(
            print.id,
            OpenStop {
                event_id: event.id,
                reached,
                since: event.received_at,
                reminders: 0,
                heater,
                anchor: position,
                stand: position.map(|at| Stand {
                    at,
                    since: self.clock().elapsed(),
                    still: false,
                }),
            },
        );
        // The printer sends one line for a pause pressed at its screen and for
        // one it makes itself, so this is recorded as a pause too.
        if cause == PrinterStopCause::PrinterRequest {
            self.note_printer_asked_pause(print.id);
            self.record_outside_pause(print.id, false).await?;
        }
        Ok(())
    }

    /// Follow one read of a print's job against the stop it waits at: record
    /// its end once the job has moved on, or the reminder now due.
    ///
    /// # Errors
    ///
    /// The store's own error when what changed could not be recorded.
    pub(crate) async fn follow_printer_stop(
        &self,
        print: &PrintRecord,
        job: &JobSnapshot,
    ) -> Result<(), CoreError> {
        self.follow_pause_asked(print.id, job);
        if !self.printer_stop_open(print.id) {
            return Ok(());
        }
        let printer = self.read_snapshot().await.ok();
        let position = position_of(print, job);
        let now = self.clock().elapsed();
        let settle = self.config().printer_poll;
        let heating = self.resume_unanswered(print.id);
        let Some(stop) = ({
            let mut stops = self.printer_stops();
            let Some(stop) = stops.get_mut(&print.id) else {
                return Ok(());
            };
            if let Some(target) = printer.as_ref().and_then(nozzle_target) {
                stop.heater = stop.heater.read(target <= 0.0);
            }
            let moved = position
                .is_some_and(|position| moved_on(stop, position, job, now, settle, heating));
            moved.then(|| stops.remove(&print.id)).flatten()
        }) else {
            return self
                .remind_if_due(print.id, printer.as_ref().and_then(nozzle_reading))
                .await;
        };
        let written = self
            .end_printer_stop(print.id, &stop, StopEnd::Moving)
            .await;
        // Put back what a failed write took, so the next read retries it.
        if written.is_err() {
            self.printer_stops().entry(print.id).or_insert(stop);
            return written;
        }
        self.note_stop_carried_on(print.id).await
    }

    /// Send the reminder due now for one print's stop, when one is.
    async fn remind_if_due(
        &self,
        print_id: PrintId,
        nozzle_c: Option<f64>,
    ) -> Result<(), CoreError> {
        let now = self.clock().now();
        let (stop, sent_before, reminder, waited_s) = {
            let mut stops = self.printer_stops();
            let Some(stop) = stops.get_mut(&print_id) else {
                return Ok(());
            };
            let waited_s = seconds_between(stop.since, now).max(0);
            let waited = Duration::from_secs(u64::try_from(waited_s).unwrap_or_default());
            let due = REMINDERS.iter().filter(|at| waited >= **at).count();
            let due = u32::try_from(due).unwrap_or(u32::MAX);
            if due <= stop.reminders {
                return Ok(());
            }
            let sent_before = stop.reminders;
            stop.reminders = due;
            (stop.clone(), sent_before, due, waited_s)
        };
        let payload = PrinterStopWaitingPayload {
            stop_event_id: stop.event_id,
            reminder,
            waited_s,
            nozzle_c,
            nozzle_heater_off: stop.heater.off(),
            message: reminder_message(&stop.reached, reminder, waited_s, stop.heater.off()),
        };
        let written = self
            .append_system_event(print_id, EventBody::of(&payload)?)
            .await;
        // Put back what a failed write took, so the next read retries it.
        if written.is_err()
            && let Some(held) = self.printer_stops().get_mut(&print_id)
        {
            held.reminders = sent_before;
        }
        written.map(|_| ())
    }

    /// Record one stop over.
    async fn end_printer_stop(
        &self,
        print_id: PrintId,
        stop: &OpenStop,
        end: StopEnd,
    ) -> Result<(), CoreError> {
        let waited_s = seconds_between(stop.since, self.clock().now()).max(0);
        let payload = PrinterStopEndedPayload {
            stop_event_id: stop.event_id,
            waited_s,
            nozzle_heater_off: stop.heater.was_off(),
            message: ended_message(waited_s, stop.heater, end),
        };
        self.append_system_event(print_id, EventBody::of(&payload)?)
            .await
            .map(|_| ())
    }

    /// Record the stop of a print that is closing over, as the print ends,
    /// and forget what is held of its pauses. The stop is forgotten whether or
    /// not its end could be written: the print is over, so nothing would read
    /// it again to retry, and holding it would report a stop on a print that
    /// has ended.
    ///
    /// # Errors
    ///
    /// The store's own error when the end could not be recorded.
    pub(crate) async fn close_printer_stop(&self, print_id: PrintId) -> Result<(), CoreError> {
        self.forget_pause_asked(print_id);
        self.forget_stop_hold(print_id);
        let Some(stop) = self.printer_stops().remove(&print_id) else {
            return Ok(());
        };
        self.end_printer_stop(print_id, &stop, StopEnd::PrintEnded)
            .await
    }

    /// Read every open print's stop back from the history, as a server starts:
    /// a print that was stopped when the last one stopped is still stopped,
    /// and has had the reminders its history records.
    ///
    /// # Errors
    ///
    /// The store's own error when the open prints or a history could not be
    /// read.
    pub async fn restore_printer_stops(&self) -> Result<(), CoreError> {
        let kinds: Vec<EventKind> = [
            PrinterStopReachedPayload::KIND,
            PrinterStopWaitingPayload::KIND,
            PrinterStopEndedPayload::KIND,
        ]
        .into_iter()
        .filter_map(|kind| EventKind::new(kind).ok())
        .collect();
        let open = self.stores().prints.open_prints().await?;
        // What was set before this server started is not known here.
        self.note_restarted_during(open.iter().map(|print| print.id));
        for print in open {
            let mut history = self
                .stores()
                .events
                .history(HistoryQuery {
                    print_id: print.id,
                    kinds: kinds.clone(),
                    since: None,
                    until: None,
                    limit: Some(MAX_HISTORY_LIMIT),
                })
                .await?;
            history.reverse();
            if let Some(stop) = open_stop_of(&history) {
                self.printer_stops().insert(print.id, stop);
            }
        }
        Ok(())
    }

    /// The decision taken, or — for a pause, a resume or an adjustment of a
    /// print the printer stopped by itself, or a pause or a resume while
    /// `OctoPrint` is pausing, paused or resuming — its refusal. A cancel is
    /// never refused here.
    ///
    /// # Errors
    ///
    /// None of its own; the job is read, and a job that cannot be read is no
    /// reason to refuse.
    pub(crate) async fn refusing_while_stopped(
        &self,
        action: &PrintAction,
        print: Option<&PrintRecord>,
        decided: PolicyDecision,
    ) -> PolicyDecision {
        let Some(print) = print.filter(|print| print.ended_at.is_none()) else {
            return decided;
        };
        let kind = action.kind();
        if kind != ActionKind::Resume && !REFUSED_WHILE_STOPPED.contains(&kind) {
            return decided;
        }
        let stop = self.printer_stops().get(&print.id).cloned();
        let job = self.read_job().await.ok();
        let transition = job.as_ref().and_then(|job| job.pause_transition);
        if let Some(stop) = &stop
            && REFUSED_WHILE_STOPPED.contains(&kind)
        {
            return PolicyDecision::Rejected(stop.refusal());
        }
        if kind == ActionKind::Pause {
            let pending = transition == Some(PauseTransition::Pausing)
                || job
                    .as_ref()
                    .is_some_and(|job| job.state == PrinterState::Paused);
            let ruled_on_state = matches!(
                &decided,
                PolicyDecision::Accepted
                    | PolicyDecision::Rejected(RejectionReason::InvalidFromState { .. })
            );
            return if pending && ruled_on_state {
                PolicyDecision::Rejected(RejectionReason::PauseAlreadyPending)
            } else {
                decided
            };
        }
        // A resume: the agent's is refused as it always is.
        let PrintAction::Resume {
            user_approved,
            actor,
            ..
        } = action
        else {
            return decided;
        };
        if actor.class() != ActorClass::Operator {
            return decided;
        }
        let at_screen = |stop: &OpenStop| RejectionReason::ContinueAtPrinter {
            stop_event_id: stop.event_id,
            message: continue_message(stop.reached.cause, stop.heater.off()),
        };
        if let Some(state) = transition {
            return PolicyDecision::Rejected(match &stop {
                Some(stop) if holder_of(job.as_ref()) == PrinterStopHolder::PrinterScreen => {
                    at_screen(stop)
                }
                _ => RejectionReason::PauseStateChanging {
                    state,
                    message: changing_message(state),
                },
            });
        }
        let Some(stop) = stop else {
            return decided;
        };
        match holder_of(job.as_ref()) {
            PrinterStopHolder::PrinterScreen => PolicyDecision::Rejected(at_screen(&stop)),
            PrinterStopHolder::Octoprint if !user_approved => {
                PolicyDecision::Rejected(RejectionReason::ResumeNotApproved {
                    stop_event_id: stop.event_id,
                })
            }
            PrinterStopHolder::Octoprint => decided,
        }
    }
}

/// Whether a stopped job read at one position has moved on from where it
/// stood: see the module's "Ended". Every other read is noted as where it
/// stands.
fn moved_on(
    stop: &mut OpenStop,
    position: u64,
    job: &JobSnapshot,
    now: Duration,
    settle: Duration,
    heating: bool,
) -> bool {
    let anchor = *stop.anchor.get_or_insert(position);
    let paused = job.state == PrinterState::Paused;
    if !paused && position > anchor.saturating_add(PLANNED_CHANGE_REACH_BYTES) {
        return true;
    }
    let fresh = Stand {
        at: position,
        since: now,
        still: false,
    };
    let Some(stand) = stop.stand.as_mut() else {
        stop.stand = Some(fresh);
        return false;
    };
    if position == stand.at {
        stand.still |= now.saturating_sub(stand.since) >= settle;
        return false;
    }
    if position > stand.at && stand.still && !paused {
        return !heating;
    }
    *stand = fresh;
    false
}
