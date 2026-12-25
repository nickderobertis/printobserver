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
//! # Paused
//!
//! Every hold printobserver did not begin itself is one [`PrintPausedPayload`],
//! written once, as the operator's by the rule a resume's is:
//!
//! - **The printer asking its host to pause** is written as it asks, by the
//!   route `printer`, beside the stop it opens ([`crate::printer_stop`]). The
//!   printer sends the same line whoever or whatever paused it, so the message
//!   says only that the printer paused.
//! - **A pause a read found** is written once it has stood
//!   [`PAUSE_NAMED_WITHIN`], or ended, whichever is first: long enough for the
//!   alert of a detector that made it, and the signal of a printer's own stop,
//!   to arrive. Its route is `octoprint` when the printer's terminal was read
//!   throughout and showed the printer asking for no pause, and `unknown`
//!   otherwise.
//!
//! A pause asked here, a planned change and any other stop of the printer's own
//! are recorded as what they are, and never as one of these. Neither is a pause
//! made while such a stop holds the print: the stop is what is resumed.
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
//! `OctoPrint` itself resuming the job, or its terminal showed it sending the
//! printer's own resume; and `unknown` otherwise.
//!
//! # Time to move
//!
//! A print just resumed has not carried on yet. `OctoPrint` sends one line of
//! the file straight after the resume, which moves its file position, and then
//! nothing for as long as the printer takes to heat up and move back over the
//! print: minutes, for a printer that let its heaters cool. So what counts as
//! the print moving depends on how it was paused ([`OwnPause`]):
//!
//! - **With the printer's own pause** (`M601`), the printer answers the resume
//!   that lifts it (`M602`) with `// action:resume` once it is printing again,
//!   and that answer is the print moving. It is no resume of its own, and none
//!   made at the printer. A position more than [`PLANNED_CHANGE_REACH_BYTES`]
//!   on counts too, so an answer that never comes holds nothing for good.
//! - **With a terminal that could not be read** at any time since the pause, the
//!   position advancing a second time is: its first advance is that one line.
//!   So it is when the printer's own pause was never seen lifted.
//! - **Otherwise** the position advancing past where the print stood is.
//!
//! Until then, or until [`RESUME_SETTLE`] has passed,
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
use printobserver_types::{
    EventBody, EventId, EventKind, EventPayload, EventSource, PrintId, Timestamp,
};

use crate::clock::seconds_between;
use crate::error::CoreError;
use crate::events::PendingTurn;
use crate::gcode_index::PLANNED_CHANGE_REACH_BYTES;
use crate::kinds::{
    ActionExecutedPayload, ActionRequestedPayload, LastResume, PrintPausedPayload,
    PrintResumedPayload, PrinterStopReachedPayload, ResumeRoute, ResumedBy, ResumedOver,
    agent_source, operator_source, system_source,
};
use crate::planned::position_of;
use crate::printer_stop::waited_words;
use crate::records::{ActorClass, PrintAction, PrintRecord};
use crate::resume_restore::{HoldFacts, StoppedBy};
use crate::store::{EventDraft, HistoryQuery, MAX_HISTORY_LIMIT};
use crate::supervisor::Supervisor;

/// How long after a resume the print is given no look and no scheduled check
/// while its file position has not moved: 3 minutes.
pub const RESUME_SETTLE: Duration = Duration::from_secs(3 * 60);

/// How long a pause a read found has stood before it is recorded as made
/// outside printobserver: 10 seconds, for what names it otherwise to arrive.
pub const PAUSE_NAMED_WITHIN: Duration = Duration::from_secs(10);

/// How long a pause or a resume being sent from here is waited for before a
/// read of the job is taken at its word again: a request that never came back
/// holds nothing for good.
const ASKED_WITHIN: Duration = Duration::from_secs(60);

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
    /// When it began, on the clock's elapsed time.
    began: Duration,
    /// Whether the printer asked its host for it.
    printer_asked: bool,
    /// Whether this server's first read of the print found it, so it may have
    /// begun, and been recorded, before this server started.
    found_at_start: bool,
    /// Whether it is recorded as a pause made outside printobserver.
    paused: Recorded,
}

/// How far the record of a pause made outside printobserver has got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Recorded {
    /// It is not written.
    #[default]
    Not,
    /// It is being written now.
    Writing,
    /// It is written, or known to need no writing.
    Done,
}

impl Hold {
    const fn new(since: Timestamp, began: Duration) -> Self {
        Self {
            since,
            began,
            printer_asked: false,
            found_at_start: false,
            paused: Recorded::Not,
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

    /// Whether it is a pause made outside printobserver that is still to be
    /// recorded: one a read found or the printer asked for, not asked here, and
    /// not a stop recorded as the printer's own.
    const fn owes_pause(&self) -> bool {
        let asked_here = matches!(
            &self.over,
            Some(Over {
                by: StoppedBy::Agent | StoppedBy::Operator | StoppedBy::Printobserver,
                ..
            })
        );
        matches!(self.paused, Recorded::Not)
            && !asked_here
            && (self.printer_asked || (!self.stop && !matches!(self.taken, Taken::Unread)))
    }
}

/// The printer's own pause (`M601`), and the resume that lifts it, as the
/// terminal showed them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnPause {
    /// The host sent it, and the printer has not answered.
    Asked,
    /// A resume was seen before any answer: this pause's, its answer missed, or
    /// one of a stop the pause is queued behind.
    Queued(OwnResume),
    /// The printer answered that it paused.
    Holding,
    /// The printer answered, and its resume has got this far.
    Lifting(OwnResume),
}

impl OwnPause {
    /// How far its resume has got, when anything has been seen of one.
    const fn lifting(self) -> Option<OwnResume> {
        match self {
            Self::Asked | Self::Holding => None,
            Self::Queued(resume) | Self::Lifting(resume) => Some(resume),
        }
    }

    /// Note how far its resume has got.
    const fn lift(&mut self, resume: OwnResume) {
        *self = match self {
            Self::Asked | Self::Queued(_) => Self::Queued(resume),
            Self::Holding | Self::Lifting(_) => Self::Lifting(resume),
        };
    }
}

/// How far the resume of the printer's own pause has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnResume {
    /// The host sent it (`M602`), and the printer has not answered: it is
    /// heating up and moving back over the print.
    Sent,
    /// The printer said it is printing again.
    CarriedOn,
    /// The printer said so with no resume sent to it: it was resumed there.
    AtPrinter,
}

/// Which of a print's pauses the printer's own was seen in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Own {
    /// Neither its current pause nor the one its latest resume ended.
    #[default]
    Unseen,
    /// Its current pause.
    Now(OwnPause),
    /// The pause its latest resume, already recorded, ended.
    Over(OwnPause),
}

impl Own {
    /// The pause, whichever it is.
    const fn pause_mut(&mut self) -> Option<&mut OwnPause> {
        match self {
            Self::Unseen => None,
            Self::Now(pause) | Self::Over(pause) => Some(pause),
        }
    }

    /// Whether the printer was sent its resume and has not answered.
    const fn answering(self) -> bool {
        match self {
            Self::Unseen => false,
            Self::Now(pause) | Self::Over(pause) => {
                matches!(pause.lifting(), Some(OwnResume::Sent))
            }
        }
    }
}

/// What counts as a print just resumed moving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moves {
    /// The printer's answer, which has come.
    Now,
    /// The printer's answer, which has not come.
    AtAnswer,
    /// The file position advancing.
    AtFirstAdvance,
    /// The file position advancing again after its first advance.
    AtSecondAdvance,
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
    fn open(&mut self, hold: Hold) {
        if !matches!(self, Self::Held(_)) {
            *self = Self::Held(hold);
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
    /// Where the first read past there found it.
    advanced: Option<u64>,
    /// When it counted as moving, once it has.
    moved_at: Option<Timestamp>,
}

/// What the printer watch has been able to read of one print.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Watched {
    /// Whether it has read the print's job.
    job: bool,
    /// Whether the terminal could not be read at any time since the print last
    /// ran on, so what it said of a pause may have been missed.
    terminal_missed: bool,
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
    /// The printer's own pause.
    own: Own,
    /// What the watch has been able to read of it.
    watched: Watched,
    /// When a pause or a resume being sent from here now was begun, on the
    /// clock's elapsed time.
    asking: Option<Duration>,
}

impl PauseMemo {
    /// Open a hold, when none is: what is known of an earlier pause's resume
    /// says nothing of it.
    fn hold(&mut self, hold: Hold) {
        if !matches!(self.holding, Holding::Held(_)) {
            if matches!(self.own, Own::Over(_)) {
                self.own = Own::Unseen;
            }
            self.holding.open(hold);
        }
    }

    /// Note one read of the job, `began` being the hold it opens when it finds
    /// one, begun as the read was made.
    fn note_read(
        &mut self,
        mut began: Hold,
        job: &JobSnapshot,
        in_pause: bool,
        position: Option<u64>,
        channel_down: bool,
    ) {
        let ours = self.asking(began.began);
        self.watched.terminal_missed |= channel_down;
        began.found_at_start &= !core::mem::replace(&mut self.watched.job, true);
        if in_pause && self.holding != Holding::ResumedHere {
            self.hold(began);
        }
        let Some(hold) = self.holding.hold_mut() else {
            return;
        };
        if in_pause {
            let taken = if job.state == PrinterState::Paused {
                Taken::Paused
            } else {
                Taken::Pausing
            };
            hold.taken = hold.taken.max(taken);
            hold.stood_at = position.or(hold.stood_at);
        }
        if job.pause_transition == Some(PauseTransition::Resuming) && !ours {
            hold.shown.get_or_insert(ResumeRoute::Octoprint);
        }
    }

    /// Whether a pause or a resume is being sent from here at `now`.
    fn asking(&self, now: Duration) -> bool {
        self.asking
            // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
            .is_some_and(|began| now.saturating_sub(began) < ASKED_WITHIN)
    }

    /// What counts as the latest resume moving.
    fn moves(&self) -> Moves {
        let missed = self.watched.terminal_missed;
        match self.own {
            Own::Over(pause) => match pause.lifting() {
                Some(OwnResume::CarriedOn) => Moves::Now,
                Some(OwnResume::Sent) if !missed => Moves::AtAnswer,
                Some(OwnResume::AtPrinter) => Moves::AtFirstAdvance,
                Some(OwnResume::Sent) | None => Moves::AtSecondAdvance,
            },
            Own::Unseen | Own::Now(_) if missed => Moves::AtSecondAdvance,
            Own::Unseen | Own::Now(_) => Moves::AtFirstAdvance,
        }
    }

    /// Note what is known at `now` of the latest resume, its job read at
    /// `position` when it was read: the first read says where it stood, and a
    /// later one past there is an advance.
    fn note_moved(&mut self, position: Option<u64>, now: Timestamp) {
        let moves = self.moves();
        let Some(resumed) = self
            .resumed
            .as_mut()
            .filter(|resumed| resumed.moved_at.is_none())
        else {
            return;
        };
        if moves == Moves::Now {
            resumed.moved_at = Some(now);
            return;
        }
        let Some(position) = position else {
            return;
        };
        let Some(from) = resumed.from else {
            resumed.from = Some(position);
            return;
        };
        if position <= from {
            return;
        }
        let carried_on = match moves {
            Moves::Now | Moves::AtFirstAdvance => true,
            Moves::AtSecondAdvance => resumed.advanced.is_some_and(|first| position > first),
            Moves::AtAnswer => position > from.saturating_add(PLANNED_CHANGE_REACH_BYTES),
        };
        resumed.advanced.get_or_insert(position);
        if carried_on {
            resumed.moved_at = Some(now);
        }
    }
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

/// The sentence a pause made outside printobserver is recorded with: what made
/// it when that is known, and where only as far as something shows it.
fn paused_message(route: ResumeRoute, by: Option<StoppedBy>) -> String {
    let detector = by == Some(StoppedBy::FailureDetector);
    match route {
        ResumeRoute::Printer => "The printer paused the print and told OctoPrint so; \
             printobserver did not ask for it. The printer says the same whether somebody \
             paused it at its screen or it paused by itself."
            .to_owned(),
        ResumeRoute::Octoprint if detector => {
            "The failure detector paused the print through OctoPrint, not printobserver.".to_owned()
        }
        ResumeRoute::Octoprint => {
            "The print was paused in OctoPrint, not by printobserver.".to_owned()
        }
        ResumeRoute::Printobserver | ResumeRoute::Unknown if detector => {
            "The failure detector paused the print, not printobserver.".to_owned()
        }
        ResumeRoute::Printobserver | ResumeRoute::Unknown => {
            "The print was paused outside printobserver; nothing shows where.".to_owned()
        }
    }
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
        let began = self.new_hold();
        let mut memos = self.pause_memos();
        let memo = memos.entry(print_id).or_default();
        memo.asking = None;
        memo.hold(began);
        if let Some(hold) = memo.holding.hold_mut() {
            hold.stop |= stop;
            if hold.over.is_none() {
                hold.over = over;
            }
        }
    }

    /// A hold begun now.
    fn new_hold(&self) -> Hold {
        Hold::new(self.clock().now(), self.clock().elapsed())
    }

    /// Note that a pause or a resume of a print is about to be sent from here:
    /// a read finding it taken before its answer is that request's, and nobody
    /// else's.
    pub(crate) fn note_asking(&self, print_id: PrintId) {
        let now = self.clock().elapsed();
        self.pause_memos().entry(print_id).or_default().asking = Some(now);
    }

    /// Note that the pause or the resume being sent from here did not go
    /// through.
    pub(crate) fn note_asked_in_vain(&self, print_id: PrintId) {
        if let Some(memo) = self.pause_memos().get_mut(&print_id) {
            memo.asking = None;
        }
    }

    /// Note that the push channel went down, so what the terminal says of any
    /// pause may be missed from now.
    pub(crate) fn note_terminal_unread(&self) {
        for memo in self.pause_memos().values_mut() {
            memo.watched.terminal_missed = true;
        }
    }

    /// Note that the host was seen sending the print's printer its own pause.
    pub(crate) fn note_firmware_pause_sent(&self, print_id: PrintId) {
        self.pause_memos().entry(print_id).or_default().own = Own::Now(OwnPause::Asked);
    }

    /// Forget the printer's own pause in a print whose planned change was
    /// carried on from: it was that change's.
    pub(crate) fn forget_own_pause(&self, print_id: PrintId) {
        if let Some(memo) = self.pause_memos().get_mut(&print_id) {
            memo.own = Own::Unseen;
        }
    }

    /// Note that the printer said it paused the print: an answer to its own
    /// pause when the host was seen sending it, which this answers. Whatever
    /// was seen resumed before it was a stop the pause had queued behind.
    pub(crate) fn note_firmware_answered(&self, print_id: PrintId) -> bool {
        let mut memos = self.pause_memos();
        let Some(memo) = memos.get_mut(&print_id) else {
            return false;
        };
        let Own::Now(own) = &mut memo.own else {
            return false;
        };
        if matches!(own, OwnPause::Asked | OwnPause::Queued(_)) {
            *own = OwnPause::Holding;
            if let Some(hold) = memo.holding.hold_mut() {
                hold.shown = None;
            }
        }
        true
    }

    /// Whether the printer was sent its own pause in this pause and answered
    /// that it paused.
    pub(crate) fn firmware_pause_answered(&self, print_id: PrintId) -> bool {
        self.pause_memos().get(&print_id).is_some_and(|memo| {
            matches!(memo.own, Own::Now(OwnPause::Holding | OwnPause::Lifting(_)))
        })
    }

    /// Note that the host was seen sending the print's printer its own resume:
    /// sent through the host, unless the printer had already said it resumed.
    pub(crate) fn note_firmware_resume_sent(&self, print_id: PrintId) {
        let now = self.clock().elapsed();
        let mut memos = self.pause_memos();
        let Some(memo) = memos.get_mut(&print_id) else {
            return;
        };
        // Its pause may have gone out while the terminal was not read.
        if memo.watched.terminal_missed && !matches!(memo.own, Own::Now(_)) {
            memo.own = Own::Now(OwnPause::Asked);
        }
        if let Some(own) = memo.own.pause_mut()
            && own.lifting().is_none()
        {
            own.lift(OwnResume::Sent);
        }
        let ours = memo.asking(now);
        if let Some(hold) = memo.holding.hold_mut()
            && hold.shown.is_none()
            && !ours
        {
            hold.shown = Some(ResumeRoute::Octoprint);
        }
    }

    /// Whether the printer was sent its own resume and has not answered yet, so
    /// a print whose file position moved is not moving.
    pub(crate) fn resume_unanswered(&self, print_id: PrintId) -> bool {
        self.pause_memos()
            .get(&print_id)
            .is_some_and(|memo| !memo.watched.terminal_missed && memo.own.answering())
    }

    /// Note that the printer's terminal asked its host to resume the print:
    /// the answer to its own resume when the host was seen sending it, which is
    /// the print carrying on and nothing more, and otherwise a resume made at
    /// the printer. A print then owed its putting back is given it now.
    pub(crate) fn note_printer_asked_resume(&self, print_id: PrintId) {
        let now = self.clock().now();
        let moved = {
            let mut memos = self.pause_memos();
            let Some(memo) = memos.get_mut(&print_id) else {
                return;
            };
            let unread = memo.watched.terminal_missed;
            let over = matches!(memo.own, Own::Over(_));
            let at_printer = match memo.own.pause_mut() {
                Some(own) => match own.lifting() {
                    Some(OwnResume::Sent) => {
                        own.lift(OwnResume::CarriedOn);
                        false
                    }
                    // Its resume was missed, or was sent from a script that
                    // carries none: the printer is printing again either way.
                    None if over || unread => {
                        own.lift(OwnResume::CarriedOn);
                        false
                    }
                    None => {
                        own.lift(OwnResume::AtPrinter);
                        true
                    }
                    // The printer says it once as it resumes and may say it
                    // again once it has.
                    Some(OwnResume::CarriedOn) => false,
                    Some(OwnResume::AtPrinter) => !over,
                },
                None => true,
            };
            if at_printer && let Some(hold) = memo.holding.hold_mut() {
                hold.shown = Some(ResumeRoute::Printer);
            }
            memo.note_moved(None, now);
            memo.moves() == Moves::Now
                && memo
                    .resumed
                    .as_ref()
                    .is_some_and(|resumed| resumed.moved_at.is_some())
        };
        if moved && !self.printer_stop_open(print_id) {
            self.may_put_back(print_id, now);
        }
    }

    /// Let the putting back one print is owed run, the print having carried on
    /// at `moved_on_at`: its chamber is read from here on.
    pub(crate) fn may_put_back(&self, print_id: PrintId, moved_on_at: Timestamp) {
        if self.put_back_ready(print_id, moved_on_at) {
            self.read_chamber_after_resume();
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

    /// When a print resumed counted as moving, once it has, by what the
    /// terminal has shown and its job read now.
    pub(crate) fn resume_moved(&self, print: &PrintRecord, job: &JobSnapshot) -> Option<Timestamp> {
        let now = self.clock().now();
        let mut memos = self.pause_memos();
        let memo = memos.get_mut(&print.id)?;
        memo.note_moved(position_of(print, job), now);
        memo.resumed.as_ref()?.moved_at
    }

    /// Whether a print stands still: a printer stop, or a pause a read found
    /// taken, holds it, a resume sent here has not been found taken, or it was
    /// resumed and has not moved on — or moved on and is still owed its
    /// putting back. Nothing is sent to it meanwhile
    /// ([`crate::resume_restore`]).
    pub(crate) fn standing_still(&self, print_id: PrintId) -> bool {
        self.owed_put_back(print_id).is_some() || self.stopped_or_waiting(print_id)
    }

    /// Whether a print stands still for any reason but the putting back it is
    /// owed.
    pub(crate) fn stopped_or_waiting(&self, print_id: PrintId) -> bool {
        if self.printer_stop_open(print_id) {
            return true;
        }
        // A hold no read has found taken — a pause the detector says it made
        // that the job never showed — holds nothing still.
        self.pause_memos().get(&print_id).is_some_and(|memo| {
            memo.paused
                || matches!(&memo.holding, Holding::Held(hold) if hold.taken != Taken::Unread)
                || memo.holding == Holding::ResumedHere
                || memo
                    .resumed
                    .as_ref()
                    .is_some_and(|resumed| resumed.moved_at.is_none())
        })
    }

    /// Forget a print's pauses, once it has closed.
    pub(crate) fn forget_pauses(&self, print_id: PrintId) {
        self.pause_memos().remove(&print_id);
    }

    /// Whether a print just resumed is still to be left alone: it does not
    /// count as moving yet, its job read now, and [`RESUME_SETTLE`] has not
    /// passed since.
    pub(crate) fn resume_settling(&self, print: &PrintRecord, job: &JobSnapshot) -> bool {
        let (now, at) = (self.clock().elapsed(), self.clock().now());
        let mut memos = self.pause_memos();
        let Some(memo) = memos.get_mut(&print.id) else {
            return false;
        };
        memo.note_moved(position_of(print, job), at);
        memo.resumed.as_ref().is_some_and(|resumed| {
            resumed.moved_at.is_none() && now.saturating_sub(resumed.since) < RESUME_SETTLE
        })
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
        let memo = memos.get_mut(&print.id)?;
        if let Some(job) = job {
            memo.note_moved(position_of(print, job), now);
        }
        let resumed = memo.resumed.as_ref()?;
        Some(LastResume {
            resumed_by: resumed.by,
            ago_s: seconds_between(resumed.at, now).max(0),
            resumed_over: resumed.over.clone(),
            file_position_advanced: resumed.moved_at.is_some(),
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
        // The pause it ends, when that was made outside and is not recorded. The
        // resume is recorded whatever becomes of that.
        let paused = self.record_outside_pause(print.id, true).await;
        let began = self.new_hold();
        let by = resumed_by(class);
        let route = ResumeRoute::Printobserver;
        let (hold, noted) = {
            let mut memos = self.pause_memos();
            let memo = memos.entry(print.id).or_default();
            memo.asking = None;
            let hold = memo.holding.take(Holding::ResumedHere).unwrap_or(began);
            let from = hold
                .stood_at
                .or_else(|| job.as_ref().and_then(|job| position_of(print, job)));
            let noted = self.note_resume(memo, by, route, &hold, from, false);
            (hold, noted)
        };
        self.record_resume(print.id, by, route, hold, noted).await?;
        paused
    }

    /// Record a printer stop's end as the resume of the stop, when nothing
    /// here has already resumed it. The job has moved on already, unless the
    /// printer has yet to answer its own resume.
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
            let answering = memo.own.answering();
            let noted = self.note_resume(
                memo,
                ResumedBy::Operator,
                hold.outside_route(),
                &hold,
                hold.stood_at,
                !answering,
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
            advanced: None,
            moved_at: moved.then_some(now),
        });
        // What is known of an earlier pause's resume says nothing of this one.
        memo.own = match memo.own {
            Own::Now(own) => Own::Over(own),
            Own::Unseen | Own::Over(_) => Own::Unseen,
        };
        // An answer the printer gave before this resume was found.
        memo.note_moved(None, now);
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
                if let Own::Over(own) = memo.own {
                    memo.own = Own::Now(own);
                }
                if route != ResumeRoute::Printobserver && !matches!(memo.holding, Holding::Held(_))
                {
                    memo.holding = Holding::Held(hold);
                }
                Err(error)
            }
        }
    }

    /// Note that the printer asked its host for the pause holding a print.
    pub(crate) fn note_printer_asked_pause(&self, print_id: PrintId) {
        if let Some(hold) = self
            .pause_memos()
            .get_mut(&print_id)
            .and_then(|memo| memo.holding.hold_mut())
        {
            hold.printer_asked = true;
        }
    }

    /// Record the pause holding a print as one made outside printobserver, when
    /// it is one and is not recorded: at once when the printer asked for it or
    /// when it is `over`, and otherwise once it has stood
    /// [`PAUSE_NAMED_WITHIN`].
    ///
    /// # Errors
    ///
    /// The store's own error when it could not be recorded, which the next read
    /// records.
    pub(crate) async fn record_outside_pause(
        &self,
        print_id: PrintId,
        over: bool,
    ) -> Result<(), CoreError> {
        let now = self.clock().elapsed();
        let Some((hold, unread)) = ({
            let mut memos = self.pause_memos();
            memos.get_mut(&print_id).and_then(|memo| {
                let (unread, asking) = (memo.watched.terminal_missed, memo.asking(now));
                let hold = memo.holding.hold_mut()?;
                let due = hold.printer_asked
                    || over
                    || now.saturating_sub(hold.began) >= PAUSE_NAMED_WITHIN;
                // One being sent from here now is not named yet.
                if !hold.owes_pause() || !due || (asking && !over) {
                    return None;
                }
                hold.paused = Recorded::Writing;
                Some((hold.clone(), unread))
            })
        }) else {
            return Ok(());
        };
        let written = self.write_outside_pause(print_id, &hold, unread).await;
        if let Some(hold) = self
            .pause_memos()
            .get_mut(&print_id)
            .and_then(|memo| memo.holding.hold_mut())
        {
            hold.paused = if written.is_ok() {
                Recorded::Done
            } else {
                Recorded::Not
            };
        }
        written
    }

    /// Write one pause made outside printobserver down, unless it began, and is
    /// recorded, before this server started.
    async fn write_outside_pause(
        &self,
        print_id: PrintId,
        hold: &Hold,
        unread: bool,
    ) -> Result<(), CoreError> {
        if hold.found_at_start && self.paused_before_start(print_id).await? {
            return Ok(());
        }
        let route = if hold.printer_asked {
            ResumeRoute::Printer
        } else if unread {
            ResumeRoute::Unknown
        } else {
            ResumeRoute::Octoprint
        };
        let payload = PrintPausedPayload {
            paused_by: ResumedBy::Operator,
            route,
            message: paused_message(route, hold.over.as_ref().map(|over| over.by)),
        };
        self.stores()
            .events
            .append_event(EventDraft {
                print_id: Some(print_id),
                source: system_source(),
                received_at: hold.since,
                body: EventBody::of(&payload)?,
                raw: None,
            })
            .await?;
        Ok(())
    }

    /// Whether a print's history, as this server started, ends in a pause that
    /// is already recorded: one asked here, one recorded as made outside, or a
    /// stop of the printer's own.
    async fn paused_before_start(&self, print_id: PrintId) -> Result<bool, CoreError> {
        let kinds = [
            ActionRequestedPayload::KIND,
            ActionExecutedPayload::KIND,
            PrintPausedPayload::KIND,
            PrintResumedPayload::KIND,
            PrinterStopReachedPayload::KIND,
        ]
        .into_iter()
        .filter_map(|kind| EventKind::new(kind).ok())
        .collect();
        let history = self
            .stores()
            .events
            .history(HistoryQuery {
                print_id,
                kinds,
                since: None,
                until: None,
                limit: Some(MAX_HISTORY_LIMIT),
            })
            .await?;
        let mut executed = std::collections::BTreeSet::new();
        // Newest first, so an execution is read before its request.
        for event in &history {
            if let Some(Ok(done)) = event.payload_as::<ActionExecutedPayload>() {
                executed.insert(done.action_id);
            } else if let Some(Ok(asked)) = event.payload_as::<ActionRequestedPayload>() {
                if matches!(asked.action, PrintAction::Pause { .. })
                    && executed.contains(&asked.action_id)
                {
                    return Ok(true);
                }
            } else {
                return Ok(event.kind().as_str() != PrintResumedPayload::KIND);
            }
        }
        Ok(false)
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
        let pausing = job.state == PrinterState::Printing
            && job.pause_transition == Some(PauseTransition::Pausing);
        let at_change = if pausing {
            let mut paused = job.clone();
            paused.state = PrinterState::Paused;
            self.paused_at_a_change_ahead(print, &paused).await?
        } else {
            self.paused_at_a_change_ahead(print, job).await?
        };
        let position = position_of(print, job);
        let mut began = self.new_hold();
        let now = began.began;
        let in_pause = (job.state == PrinterState::Paused || pausing) && !at_change;
        let printing = job.state == PrinterState::Printing && !pausing;
        let channel_down = self.watch_state().channel_is_down();
        began.found_at_start = self.restarted_during(print.id);
        self.pause_memos().entry(print.id).or_default().note_read(
            began,
            job,
            in_pause,
            position,
            channel_down,
        );
        // A pause is recorded before the resume that ends it.
        self.record_outside_pause(print.id, printing).await?;
        let (owed, carried_on) = {
            let mut memos = self.pause_memos();
            let memo = memos.entry(print.id).or_default();
            let mut carried_on = None;
            if printing && !memo.asking(now) {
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
                } else if memo.holding == Holding::Free
                    && !channel_down
                    && memo
                        .resumed
                        .as_ref()
                        .is_none_or(|resumed| resumed.moved_at.is_some())
                {
                    // Running on, with the terminal read again.
                    memo.watched.terminal_missed = false;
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
