//! A print carrying on from a pause or a printer stop, and the pause its agent
//! made.
//!
//! A planned change has its own record of the print carrying on
//! ([`crate::planned`]); a pause does not, because the printer is resumed by
//! whoever paused it or by a person at the machine, and often not through this
//! program at all. So the printer watch follows the job's state from one read
//! to the next for the print it is running.
//!
//! # What holds a print
//!
//! A print is held from a pause asked here and taken, a pause the failure
//! detector made, a printer stop ([`crate::printer_stop`]), or a read finding
//! `OctoPrint` pausing or paused at no planned change — whichever comes first,
//! the first that names a reason naming what the hold is over.
//!
//! # Resumed
//!
//! Every hold that ends is one [`PrintResumedPayload`], written once:
//!
//! - **A resume sent here** is recorded as it is sent, as the operator's, the
//!   agent's or printobserver's own, by the route `printobserver`. A read
//!   still finding the job paused after it is that resume being taken.
//! - **A read finding the job printing** after one found it pausing or
//!   paused is the print resumed outside this program, which is the
//!   operator's: a pause that held, and one that never finished.
//! - **A printer stop's end** ([`crate::printer_stop`]) is the resume of the
//!   stop, and the job's own state going in and out of a pause meanwhile is
//!   not one of its own.
//!
//! The route is claimed only as far as something shows it: `printer` when the
//! printer's terminal asked its host to resume, or a stop it held at its own
//! screen with `OctoPrint` never pausing ended; `octoprint` when a read found
//! `OctoPrint` itself resuming the job; and `unknown` otherwise.
//!
//! # Time to move
//!
//! As a job carries on its file position is not updated at once, so a print
//! just resumed reads as one that has not moved. Until the position has moved
//! past where it stood as it was resumed, or [`RESUME_SETTLE`] has passed,
//! the print is given no look and no scheduled check. An alert still reaches
//! its agent at once, and nothing here refuses a pause. A look the wait held
//! back is owed still, and is taken the moment it ends.
//!
//! # Carried on
//!
//! A read finding the job printing when the watch's last read of it found it
//! paused — at no planned change — is the print carrying on. It is owed a look:
//! the camera's frame, written as a
//! [`PeriodicObservationPayload`](crate::kinds::PeriodicObservationPayload),
//! and the agent's turn on it, ahead of the scheduled check however soon that
//! was due. The print's next scheduled check is then one observation interval
//! after that look, as after a planned change's. A look the print could not be
//! given — another turn holds it — is owed still, and the next read gives it;
//! any check written for the print meanwhile is that look. A scheduled check
//! that reads the job printing before the watch does starts nothing: the
//! resume is not recorded yet, so nothing would say the print has not moved
//! since it, and the watch's next read records it and owes the look.
//!
//! # While the agent's own pause holds
//!
//! A print the agent paused is given no scheduled check until it carries on:
//! the agent has stopped it for a person, and looking again at a stopped print
//! on a timer asks it to judge nothing new. Everything else still reaches it —
//! an alert, the printer acting on its own, and the look as the print carries
//! on, which is how a person's resume reaches it. A pause anybody else made
//! keeps its checks, as before.
//!
//! # What is remembered
//!
//! Holds and the latest resume are this server's own: a server started since
//! a resume states none, and waits on none.
//!
//! # Nothing here commands the machine
//!
//! This changes only when the print is looked at and when its agent is given
//! a turn. The look is a scheduled check's in everything but its time, judged
//! on the same evidence, and it sends the printer nothing.

use std::sync::PoisonError;
use std::time::Duration;

use printobserver_printer_api::{JobSnapshot, PauseTransition, PrinterState};
use printobserver_types::{EventBody, EventId, EventSource, PrintId, Timestamp};

use crate::clock::seconds_between;
use crate::error::CoreError;
use crate::events::PendingTurn;
use crate::kinds::{
    LastResume, PrintResumedPayload, ResumeRoute, ResumedBy, ResumedOver, agent_source,
    operator_source, system_source,
};
use crate::planned::position_of;
use crate::printer_stop::waited_words;
use crate::records::{ActorClass, PrintRecord};
use crate::resume_restore::{HoldFacts, StoppedBy};
use crate::store::EventDraft;
use crate::supervisor::Supervisor;

/// How long after a resume the print is given no look and no scheduled check
/// while its file position has not moved: 3 minutes.
pub const RESUME_SETTLE: Duration = Duration::from_secs(3 * 60);

/// What printobserver's own message calls one hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Over {
    /// What it was over, for the record.
    record: ResumedOver,
    /// What a message calls it: `the agent's pause`, `the printer's own stop`.
    named: String,
    /// What made it.
    by: StoppedBy,
}

impl Over {
    /// A pause asked here and taken, by an actor of `class`.
    pub(crate) fn asked(class: ActorClass, reason: &str, event_id: EventId) -> Self {
        let (named, by) = match class {
            ActorClass::Agent => ("the agent's pause", StoppedBy::Agent),
            ActorClass::Operator => ("the operator's pause", StoppedBy::Operator),
            ActorClass::System => ("printobserver's pause", StoppedBy::Printobserver),
        };
        Self {
            record: ResumedOver {
                reason: reason.to_owned(),
                event_id,
            },
            named: named.to_owned(),
            by,
        }
    }

    /// The failure detector's own pause, which arrived as `event_id`.
    pub(crate) fn detector(warning: bool, event_id: EventId) -> Self {
        let reason = if warning {
            "the failure detector paused the print on a warning"
        } else {
            "the failure detector paused the print on a failure alert"
        };
        Self {
            record: ResumedOver {
                reason: reason.to_owned(),
                event_id,
            },
            named: "the failure detector's pause".to_owned(),
            by: StoppedBy::FailureDetector,
        }
    }

    /// A stop the printer made itself, recorded as `event_id`.
    pub(crate) fn printer_stop(what_happened: &str, event_id: EventId) -> Self {
        Self {
            record: ResumedOver {
                reason: format!("the printer stopped itself: {what_happened}"),
                event_id,
            },
            named: "the printer's own stop".to_owned(),
            by: StoppedBy::Printer,
        }
    }
}

/// How far reads of the job have found a hold taken.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Taken {
    /// No read has found the job pausing or paused.
    #[default]
    Unread,
    /// A read found `OctoPrint` still pausing it, and none paused.
    Pausing,
    /// A read found `OctoPrint` saying `Paused`.
    Paused,
}

/// One hold on a print, from what began it to the resume that ends it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hold {
    /// When it began.
    since: Timestamp,
    /// What it is over, once something named it.
    over: Option<Over>,
    /// Whether a printer stop holds it, whose end is its resume.
    stop: bool,
    /// How far reads have found it taken.
    taken: Taken,
    /// Where something showed it resumed, when anything has: the printer's
    /// terminal asking its host to resume, or a read finding `OctoPrint`
    /// itself resuming the job.
    shown: Option<ResumeRoute>,
    /// Where the job last stood while it was held.
    stood_at: Option<u64>,
}

impl Hold {
    const fn new(since: Timestamp) -> Self {
        Self {
            since,
            over: None,
            stop: false,
            taken: Taken::Unread,
            shown: None,
            stood_at: None,
        }
    }

    /// The route the evidence gathered over it shows, for a resume made
    /// outside this program: a stop the printer held at its own screen,
    /// `OctoPrint` never pausing, was carried on from there.
    const fn outside_route(&self) -> ResumeRoute {
        match self.shown {
            Some(route) => route,
            None if self.stop && !matches!(self.taken, Taken::Paused) => ResumeRoute::Printer,
            None => ResumeRoute::Unknown,
        }
    }
}

/// What holds a print, as this supervisor follows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Holding {
    /// Nothing.
    #[default]
    Free,
    /// A hold no resume has ended yet.
    Held(Hold),
    /// A resume sent here that no read has found taken yet: a read finding
    /// the job still paused is that resume on its way.
    ResumedHere,
}

impl Holding {
    /// The hold, when one is open.
    const fn hold_mut(&mut self) -> Option<&mut Hold> {
        match self {
            Self::Held(hold) => Some(hold),
            Self::Free | Self::ResumedHere => None,
        }
    }

    /// Open a hold begun at `now`, when none is.
    fn open(&mut self, now: Timestamp) {
        if !matches!(self, Self::Held(_)) {
            *self = Self::Held(Hold::new(now));
        }
    }

    /// Take the open hold, leaving `then` in its place, or leave this as it
    /// is when none is open.
    fn take(&mut self, then: Self) -> Option<Hold> {
        match core::mem::replace(self, then) {
            Self::Held(hold) => Some(hold),
            other => {
                *self = other;
                None
            }
        }
    }
}

/// The print's latest resume, and whether its job has moved since.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Resumed {
    /// Who resumed it.
    by: ResumedBy,
    /// What it was over.
    over: Option<ResumedOver>,
    /// When, on the clock's wall time.
    at: Timestamp,
    /// When, on the clock's elapsed time.
    since: Duration,
    /// Where the job stood as it was resumed, once a read has said.
    from: Option<u64>,
    /// Whether a read has found it past there.
    moved: bool,
}

/// What the printer watch holds of one print's pauses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PauseMemo {
    /// Whether the watch's last read of the job found it paused at no planned
    /// change.
    paused: bool,
    /// Whether the print's agent made the pause holding it.
    by_agent: bool,
    /// Whether the print is owed a look since it was found carrying on.
    look_owed: bool,
    /// What holds it now.
    holding: Holding,
    /// The latest resume.
    resumed: Option<Resumed>,
}

/// A resume its print's memo already holds as the latest, and that is still
/// to be written down.
struct NotedResume {
    /// The record to write.
    payload: PrintResumedPayload,
    /// When it was resumed, on the clock's wall time.
    at: Timestamp,
    /// The resume the memo held before it, which it holds again when this one
    /// cannot be written.
    earlier: Option<Resumed>,
}

/// Who resumed a print through this program, by the actor that asked.
const fn resumed_by(class: ActorClass) -> ResumedBy {
    match class {
        ActorClass::Operator => ResumedBy::Operator,
        ActorClass::Agent => ResumedBy::Agent,
        ActorClass::System => ResumedBy::System,
    }
}

/// The source a resume's record is written under: whoever asked, for one
/// sent here; the supervisor's, for one it found.
fn source_of(by: ResumedBy, route: ResumeRoute) -> EventSource {
    match (by, route) {
        (ResumedBy::Operator, ResumeRoute::Printobserver) => operator_source(),
        (ResumedBy::Agent, _) => agent_source(),
        _ => system_source(),
    }
}

/// The sentence a resume is recorded with: who, where when that is known,
/// after how long, and over what.
fn resumed_message(by: ResumedBy, route: ResumeRoute, paused_s: i64, hold: &Hold) -> String {
    let who = match (by, route) {
        (ResumedBy::Agent, _) => "The supervising agent resumed the print through printobserver",
        (ResumedBy::System, _) => "printobserver resumed the print itself",
        (ResumedBy::Operator, ResumeRoute::Printobserver) => {
            "The operator resumed the print through printobserver"
        }
        (ResumedBy::Operator, ResumeRoute::Octoprint) => {
            "The print was resumed in OctoPrint, not by printobserver,"
        }
        (ResumedBy::Operator, ResumeRoute::Printer) => {
            "The print was resumed at the printer, not by printobserver,"
        }
        (ResumedBy::Operator, ResumeRoute::Unknown) => {
            "The print was resumed outside printobserver"
        }
    };
    let unfinished = if hold.taken == Taken::Pausing && !hold.stop {
        ", before its pause had finished"
    } else {
        ""
    };
    let over = hold.over.as_ref().map_or_else(String::new, |over| {
        format!(
            ", over {}: {}",
            over.named,
            over.record.reason.trim_end_matches('.')
        )
    });
    format!("{who} after {}{unfinished}{over}.", waited_words(paused_s))
}

impl Supervisor {
    /// The memos, held for one read or write.
    fn pause_memos(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::BTreeMap<PrintId, PauseMemo>> {
        self.pauses.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Note a pause the print's agent made, which went through.
    pub(crate) fn note_agent_pause(&self, print_id: PrintId) {
        self.pause_memos().entry(print_id).or_default().by_agent = true;
    }

    /// Note a resume or a cancel somebody asked for, which went through: the
    /// agent's pause no longer holds the print.
    pub(crate) fn note_pause_lifted(&self, print_id: PrintId) {
        if let Some(memo) = self.pause_memos().get_mut(&print_id) {
            memo.by_agent = false;
        }
    }

    /// Note what holds a print: a hold begun now when none is, named `over`
    /// when nothing has named it yet, and held by a printer stop when `stop`.
    pub(crate) fn note_held(&self, print_id: PrintId, over: Option<Over>, stop: bool) {
        let now = self.clock().now();
        let mut memos = self.pause_memos();
        let memo = memos.entry(print_id).or_default();
        memo.holding.open(now);
        if let Some(hold) = memo.holding.hold_mut() {
            hold.stop |= stop;
            if hold.over.is_none() {
                hold.over = over;
            }
        }
    }

    /// Note that the printer's terminal asked its host to resume the print.
    pub(crate) fn note_printer_asked_resume(&self, print_id: PrintId) {
        if let Some(hold) = self
            .pause_memos()
            .get_mut(&print_id)
            .and_then(|memo| memo.holding.hold_mut())
        {
            hold.shown = Some(ResumeRoute::Printer);
        }
    }

    /// Whether the agent's own pause holds a print, as a read of its job
    /// finds it.
    pub(crate) fn agent_pause_holds(&self, print_id: PrintId, job: &JobSnapshot) -> bool {
        job.state == PrinterState::Paused
            && self
                .pause_memos()
                .get(&print_id)
                .is_some_and(|memo| memo.by_agent)
    }

    /// Note that a check was written for a print, which is any look it was
    /// owed. A check that read the job printing before the watch found the
    /// agent's pause taken — a printer still finishing its move as the pause
    /// is sent — has seen no pause end, and leaves that pause holding the
    /// print.
    pub(crate) fn note_looked(&self, print_id: PrintId) {
        if let Some(memo) = self.pause_memos().get_mut(&print_id) {
            memo.look_owed = false;
        }
    }

    /// Whether a read finds the print carried on from a pause the watch has
    /// not yet followed it out of: the watch last found it paused, or holds a
    /// pause it found taken, and this read finds it printing. The watch's next
    /// read records that resume, and it is from that resume that the print is
    /// left to settle, so a scheduled check reading it first waits for it
    /// rather than look at a print a person resumed a moment ago.
    pub(crate) fn resume_unfollowed(&self, print_id: PrintId, job: &JobSnapshot) -> bool {
        if job.state != PrinterState::Printing
            || job.pause_transition == Some(PauseTransition::Pausing)
        {
            return false;
        }
        self.pause_memos().get_mut(&print_id).is_some_and(|memo| {
            memo.paused
                || memo
                    .holding
                    .hold_mut()
                    .is_some_and(|hold| hold.taken != Taken::Unread && !hold.stop)
        })
    }

    /// What holds a print, as a check before a resume reads it: when the hold
    /// began and what made it. Nothing while no hold is open that a read
    /// found taken or a printer stop holds.
    pub(crate) fn hold_facts(&self, print_id: PrintId) -> Option<HoldFacts> {
        let mut memos = self.pause_memos();
        let hold = memos
            .get_mut(&print_id)?
            .holding
            .hold_mut()
            .filter(|hold| hold.taken != Taken::Unread || hold.stop)?;
        Some(HoldFacts {
            since: hold.since,
            by: hold.over.as_ref().map(|over| over.by),
        })
    }

    /// Whether a print resumed has moved on past where it stood as it was
    /// resumed, by its job read now.
    pub(crate) fn resume_moved(&self, print: &PrintRecord, job: &JobSnapshot) -> bool {
        let mut memos = self.pause_memos();
        let Some(resumed) = memos
            .get_mut(&print.id)
            .and_then(|memo| memo.resumed.as_mut())
        else {
            return false;
        };
        note_moved(resumed, position_of(print, job));
        resumed.moved
    }

    /// Whether a print stands still: a printer stop, or a pause a read found
    /// taken, holds it, a resume sent here has not been found taken, or it was
    /// resumed and has not moved on — or moved on and is still owed its
    /// putting back. Nothing is sent to it meanwhile
    /// ([`crate::resume_restore`]).
    pub(crate) fn standing_still(&self, print_id: PrintId) -> bool {
        if self.printer_stop_open(print_id) || self.owed_put_back(print_id).is_some() {
            return true;
        }
        // A hold no read has found taken — a pause the detector says it made
        // that the job never showed — holds nothing still.
        self.pause_memos().get(&print_id).is_some_and(|memo| {
            memo.paused
                || matches!(&memo.holding, Holding::Held(hold) if hold.taken != Taken::Unread)
                || memo.holding == Holding::ResumedHere
                || memo.resumed.as_ref().is_some_and(|resumed| !resumed.moved)
        })
    }

    /// Forget a print's pauses, once it has closed.
    pub(crate) fn forget_pauses(&self, print_id: PrintId) {
        self.pause_memos().remove(&print_id);
    }

    /// Whether a print just resumed is still to be left alone: its job,
    /// read now, has not moved past where it stood as it was resumed, and
    /// [`RESUME_SETTLE`] has not passed since.
    pub(crate) fn resume_settling(&self, print: &PrintRecord, job: &JobSnapshot) -> bool {
        let now = self.clock().elapsed();
        let mut memos = self.pause_memos();
        let Some(resumed) = memos
            .get_mut(&print.id)
            .and_then(|memo| memo.resumed.as_mut())
        else {
            return false;
        };
        note_moved(resumed, position_of(print, job));
        !resumed.moved && now.saturating_sub(resumed.since) < RESUME_SETTLE
    }

    /// The print's latest resume, as a context read states it with the job
    /// as it was read.
    pub(crate) fn last_resume(
        &self,
        print: &PrintRecord,
        job: Option<&JobSnapshot>,
    ) -> Option<LastResume> {
        let now = self.clock().now();
        let mut memos = self.pause_memos();
        let resumed = memos.get_mut(&print.id)?.resumed.as_mut()?;
        if let Some(job) = job {
            note_moved(resumed, position_of(print, job));
        }
        Some(LastResume {
            resumed_by: resumed.by,
            ago_s: seconds_between(resumed.at, now).max(0),
            resumed_over: resumed.over.clone(),
            file_position_advanced: resumed.moved,
        })
    }

    /// Record the resume this program sent for a print, by an actor of
    /// `class`, ending whatever held it.
    ///
    /// # Errors
    ///
    /// The store's own error when the resume could not be recorded.
    pub(crate) async fn note_resumed_here(
        &self,
        print: &PrintRecord,
        class: ActorClass,
    ) -> Result<(), CoreError> {
        let job = self.read_job().await.ok();
        let now = self.clock().now();
        let by = resumed_by(class);
        let route = ResumeRoute::Printobserver;
        let (hold, noted) = {
            let mut memos = self.pause_memos();
            let memo = memos.entry(print.id).or_default();
            let hold = memo
                .holding
                .take(Holding::ResumedHere)
                .unwrap_or_else(|| Hold::new(now));
            let from = hold
                .stood_at
                .or_else(|| job.as_ref().and_then(|job| position_of(print, job)));
            let noted = self.note_resume(memo, by, route, &hold, from, false);
            (hold, noted)
        };
        self.record_resume(print.id, by, route, hold, noted).await
    }

    /// Record a printer stop's end as the resume of the stop, when nothing
    /// here has already resumed it. The job has moved on already.
    ///
    /// # Errors
    ///
    /// The store's own error when the resume could not be recorded.
    pub(crate) async fn note_stop_carried_on(&self, print_id: PrintId) -> Result<(), CoreError> {
        let (hold, noted) = {
            let mut memos = self.pause_memos();
            let Some(memo) = memos.get_mut(&print_id) else {
                return Ok(());
            };
            if !memo.holding.hold_mut().is_some_and(|hold| hold.stop) {
                return Ok(());
            }
            let Some(hold) = memo.holding.take(Holding::Free) else {
                return Ok(());
            };
            // The job has moved on already.
            let noted = self.note_resume(
                memo,
                ResumedBy::Operator,
                hold.outside_route(),
                &hold,
                None,
                true,
            );
            (hold, noted)
        };
        let route = hold.outside_route();
        self.record_resume(print_id, ResumedBy::Operator, route, hold, noted)
            .await
    }

    /// A printer stop's end with the print, which no resume follows.
    pub(crate) fn forget_stop_hold(&self, print_id: PrintId) {
        if let Some(memo) = self.pause_memos().get_mut(&print_id)
            && memo.holding.hold_mut().is_some_and(|hold| hold.stop)
        {
            memo.holding = Holding::Free;
        }
    }

    /// Remember one resume as the print's latest, under the same lock that
    /// ended its hold, and answer the record it is written down as.
    ///
    /// Noted any later — once its record is written — the memo would say for
    /// as long as the write takes that nothing holds the print and nothing
    /// resumed it, and a scheduled check reading it then would look at a print
    /// a person resumed a moment ago, before it has had time to move.
    fn note_resume(
        &self,
        memo: &mut PauseMemo,
        by: ResumedBy,
        route: ResumeRoute,
        hold: &Hold,
        from: Option<u64>,
        moved: bool,
    ) -> NotedResume {
        let now = self.clock().now();
        let paused_s = seconds_between(hold.since, now).max(0);
        let payload = PrintResumedPayload {
            resumed_by: by,
            route,
            paused_s,
            resumed_over: hold.over.as_ref().map(|over| over.record.clone()),
            message: resumed_message(by, route, paused_s, hold),
        };
        let earlier = memo.resumed.replace(Resumed {
            by,
            over: payload.resumed_over.clone(),
            at: now,
            since: self.clock().elapsed(),
            from,
            moved,
        });
        NotedResume {
            payload,
            at: now,
            earlier,
        }
    }

    /// Write one resume down that [`Self::note_resume`] noted. A resume that
    /// could not be written is forgotten again and its hold put back, so the
    /// next read writes it.
    async fn record_resume(
        &self,
        print_id: PrintId,
        by: ResumedBy,
        route: ResumeRoute,
        hold: Hold,
        noted: NotedResume,
    ) -> Result<(), CoreError> {
        let written = match EventBody::of(&noted.payload) {
            Ok(body) => self
                .stores()
                .events
                .append_event(EventDraft {
                    print_id: Some(print_id),
                    source: source_of(by, route),
                    received_at: noted.at,
                    body,
                    raw: None,
                })
                .await
                .map_err(CoreError::from),
            Err(error) => Err(CoreError::from(error)),
        };
        match written {
            Ok(event) => {
                self.owe_put_back(print_id, event.id, route);
                Ok(())
            }
            Err(error) => {
                let mut memos = self.pause_memos();
                let memo = memos.entry(print_id).or_default();
                memo.resumed = noted.earlier;
                if route != ResumeRoute::Printobserver && !matches!(memo.holding, Holding::Held(_))
                {
                    memo.holding = Holding::Held(hold);
                }
                Err(error)
            }
        }
    }

    /// Follow one read of the running print's job: note a pause, find it
    /// carried on from one and record that resume, and give it the look that
    /// is then owed once it has had time to move.
    ///
    /// # Errors
    ///
    /// The store's own error when the resume or the look could not be written
    /// down.
    pub(crate) async fn follow_pauses(
        &self,
        print: &PrintRecord,
        job: &JobSnapshot,
    ) -> Result<Option<PendingTurn>, CoreError> {
        let at_change = self.paused_at_a_change_ahead(print, job).await?;
        let position = position_of(print, job);
        let now = self.clock().now();
        let pausing = job.state == PrinterState::Printing
            && job.pause_transition == Some(PauseTransition::Pausing);
        let in_pause = (job.state == PrinterState::Paused && !at_change) || pausing;
        let printing = job.state == PrinterState::Printing && !pausing;
        let (owed, carried_on) = {
            let mut memos = self.pause_memos();
            let memo = memos.entry(print.id).or_default();
            if in_pause && memo.holding != Holding::ResumedHere {
                memo.holding.open(now);
            }
            if let Some(hold) = memo.holding.hold_mut() {
                if in_pause {
                    let taken = if job.state == PrinterState::Paused {
                        Taken::Paused
                    } else {
                        Taken::Pausing
                    };
                    hold.taken = hold.taken.max(taken);
                    hold.stood_at = position.or(hold.stood_at);
                }
                if job.pause_transition == Some(PauseTransition::Resuming) && hold.shown.is_none() {
                    hold.shown = Some(ResumeRoute::Octoprint);
                }
            }
            let mut carried_on = None;
            if printing {
                let ended = memo
                    .holding
                    .hold_mut()
                    .is_some_and(|hold| hold.taken != Taken::Unread && !hold.stop);
                if ended && let Some(hold) = memo.holding.take(Holding::Free) {
                    let route = hold.outside_route();
                    let from = hold.stood_at;
                    let noted =
                        self.note_resume(memo, ResumedBy::Operator, route, &hold, from, false);
                    carried_on = Some((hold, route, noted));
                    // A pause that never finished ends here, with no read
                    // having found it paused: the agent's no longer holds.
                    memo.by_agent = false;
                } else if memo.holding == Holding::ResumedHere {
                    memo.holding = Holding::Free;
                }
            }
            match job.state {
                PrinterState::Paused if !at_change => memo.paused = true,
                PrinterState::Printing if memo.paused && !pausing => {
                    memo.paused = false;
                    memo.by_agent = false;
                    memo.look_owed = true;
                }
                _ => {}
            }
            (memo.look_owed, carried_on)
        };
        if let Some((hold, route, noted)) = carried_on {
            self.record_resume(print.id, ResumedBy::Operator, route, hold, noted)
                .await?;
        }
        if !owed || self.resume_settling(print, job) {
            return Ok(None);
        }
        let scoring_failed = self.read_scoring(std::slice::from_ref(print)).await;
        let turn = self
            .observe(print.clone(), scoring_failed.as_deref(), true)
            .await?;
        if turn.is_some() {
            self.checked_after_resume
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(print.id, self.clock().elapsed());
        }
        Ok(turn)
    }
}

/// Note a read of a resumed job at `position`: the first says where it stood,
/// and a later one past there is the job moving.
const fn note_moved(resumed: &mut Resumed, position: Option<u64>) {
    let Some(position) = position else {
        return;
    };
    match resumed.from {
        None => resumed.from = Some(position),
        Some(from) if position > from => resumed.moved = true,
        Some(_) => {}
    }
}
