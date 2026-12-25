//! The supervisor, and the one call site every action passes through.
//!
//! # This module is the chokepoint
//!
//! Every action this crate takes at the printer port is issued from
//! [`Supervisor::issue_decided_action`] and from nowhere else, and that
//! function records the policy decision for the request **before** it issues
//! the call. That is structural rather than a convention, and two properties of
//! this module are what make it so:
//!
//! 1. **No other item of this crate names an action method.** A check over this
//!    crate's own sources enumerates every syntactic reference to an action
//!    method of the printer port — a call, a path taken as a value, a function
//!    pointer, an alias — and refuses one outside that function.
//! 2. **No item outside this module can obtain the handle to call one on.** The
//!    printer handle is declared once, as a private field here, and the
//!    identifier `PrinterPort` appears nowhere else in this crate. Nothing
//!    hands it out: no function anywhere returns it.
//!
//! **The decision gates actions, not port traffic.** Appending an event,
//! writing its image, reading a snapshot, running a supervision turn and
//! persisting its assessment are all port calls, none of them is an action
//! anyone requested, and none of them takes a decision — the event append in
//! particular is the *first* thing the loop does, before any decision could
//! exist. What the policy stands between is a requested
//! [`PrintAction`](crate::records::PrintAction) and the printer.
//!
//! The port's reads — `snapshot`, `job` and the three reads of the files the
//! printer holds — are outside the rule for that same reason, and are reached
//! through [`Supervisor::read_snapshot`], [`Supervisor::read_job`],
//! [`Supervisor::read_file_facts`], [`Supervisor::read_printed_files`] and
//! [`Supervisor::read_extruded_to`].
//!
//! # Nothing here sends a command string to a printer
//!
//! There is no method on the printer port that admits one, and the only
//! caller-supplied text that reaches the machine's own file API is the
//! [`FileName`](printobserver_types::FileName) newtype, which refuses anything
//! but a name.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use crate::records::{
    ActionId, ActionRecord, ActionRequest, ActorClass, ExecutionOutcome, PolicyDecision,
    PrintAction, RecoveryDecision, RecoveryRejection, ZTrust,
};
use printobserver_printer_api::{
    AxisPosition, ChamberCommand, ChamberFanMode, FileFacts, JobSnapshot, PrintedExtent,
    PrinterCommand, PrinterError, PrinterPort, PrinterSnapshot, SettingCommand, ToolFilament,
};
use printobserver_supervisor_api::SupervisorPort;
use printobserver_types::{EventPayload as _, EventRecord, FileName, PrintId, Timestamp};
use printobserver_vision_api::VisionPort;

use crate::chamber::Unread;
use crate::resume_restore::PutBack;
use crate::standing::{Setting, Shown};
use crate::store::{HistoryQuery, MAX_HISTORY_LIMIT, Stores};

use crate::block_on::block_on;
use crate::clock::{Clock, ClockReading};
use crate::config::CoreConfig;
use crate::decision::changes_the_machine;
use crate::detector::DetectorPauses;
use crate::error::CoreError;
use crate::expiry::Deadlines;
use crate::inbox::Inboxes;
use crate::kinds::{ActionExecutedPayload, ActionRequestedPayload, RecoveryRequestedPayload};
use crate::turn_access::{NoAccess, OpenedTurn, TurnAuthority};
use crate::turn_lock::TurnLocks;
use crate::watch::WatchState;

/// What became of one request that reached [`Supervisor::issue_decided_action`].
#[derive(Debug, Clone, PartialEq)]
pub struct Issued {
    /// The record of the request and the decision taken on it.
    pub record: ActionRecord,
    /// What the printer made of it, absent when the request was rejected.
    pub executed: Option<Result<(), PrinterError>>,
    /// What a speed change did with the nozzle, by the speed rule
    /// ([`crate::nozzle_follow`]); absent for every other request.
    pub nozzle: Option<crate::nozzle_follow::NozzleAnswer>,
    /// The check an operator's resume was decided on
    /// ([`crate::resume_restore`]); absent for every other request.
    pub resume_check: Option<Box<crate::resume_restore::ResumeCheck>>,
}

impl Issued {
    /// Whether the request was accepted and the printer took it.
    #[must_use]
    pub fn succeeded(&self) -> bool {
        matches!(self.executed, Some(Ok(())))
    }

    /// Why the printer refused it, when it reached the printer and was refused.
    #[must_use]
    pub fn printer_error(&self) -> Option<&PrinterError> {
        match &self.executed {
            Some(Err(error)) => Some(error),
            _ => None,
        }
    }
}

/// The status a printer port answers a method it does not implement with.
const NOT_SUPPORTED: u16 = 501;

/// What became of a recovery whose calls the printer answered so: carried
/// out, or failed at the printer — or, when its first call is one the printer
/// answers as not supported, which sent nothing, refused as one it cannot make.
fn recovery_decision_of(
    action: crate::records::RecoveryActionKind,
    executed: Result<(), PrinterError>,
    first: bool,
) -> RecoveryDecision {
    match executed {
        Ok(()) => RecoveryDecision::Executed(ExecutionOutcome::Succeeded),
        Err(PrinterError::Refused {
            status: NOT_SUPPORTED,
            detail,
        }) if first => {
            RecoveryDecision::Rejected(RecoveryRejection::PrinterCannot { action, detail })
        }
        failed @ Err(_) => RecoveryDecision::Executed(outcome_of(&failed)),
    }
}

/// What the printer made of one request, as its record keeps it.
fn outcome_of(executed: &Result<(), PrinterError>) -> ExecutionOutcome {
    match executed {
        Ok(()) => ExecutionOutcome::Succeeded,
        Err(error) => ExecutionOutcome::Failed {
            reason: error.to_string(),
        },
    }
}

/// One call a recovery makes at an action method of the printer port, which
/// only [`Supervisor::issue_decided_action`] turns into one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PortCall {
    /// One tool's target, in degrees Celsius.
    ToolTarget {
        /// The tool.
        tool: i64,
        /// The target.
        target_c: f64,
    },
    /// The bed's target, in degrees Celsius.
    BedTarget {
        /// The target.
        target_c: f64,
    },
    /// The part-cooling fan, in percent.
    Fan {
        /// The percentage.
        percent: f64,
    },
    /// One command of the port's closed vocabulary.
    Command(PrinterCommand),
}

/// What reaches the chokepoint: a print action and the decision policy took
/// on it, or a recovery and the calls it was decided to make.
#[derive(Debug, Clone)]
pub(crate) enum Decided {
    /// A print action.
    Action {
        /// The request.
        request: Box<ActionRequest>,
        /// The decision taken on it.
        decision: PolicyDecision,
        /// The print it was asked of, when it was asked of one.
        against: Option<PrintId>,
    },
    /// A recovery.
    Recovery {
        /// The request, as it is written down.
        requested: Box<RecoveryRequestedPayload>,
        /// The calls it makes, in order, or the refusal it met.
        calls: Result<Vec<PortCall>, RecoveryRejection>,
    },
    /// A bounded chamber fan speed's expiry handing the fans back to the
    /// firmware, which no percentage spells: the policy the speed passed has
    /// nothing to bound in it, and its intervention records what became of
    /// it.
    ChamberFansBack {
        /// The print the speed was held on.
        print_id: PrintId,
    },
    /// One item a resume puts back ([`crate::resume_restore`]): a value that
    /// already stood for the print, sent again as the system's, which the
    /// policy it passed when it was first sent has nothing more to bound.
    PutBack {
        /// The print it is put back for.
        print_id: PrintId,
        /// What is sent.
        send: crate::resume_restore::PutBack,
    },
}

/// What the chokepoint answers for what reached it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum IssuedAs {
    /// A print action.
    Action(Issued),
    /// A recovery.
    Recovery(RecoveryIssued),
    /// The chamber fans handed back to the firmware, and what the printer made
    /// of it.
    ChamberFansBack(Result<(), PrinterError>),
    /// One item a resume put back, and what became of it: sent only once the
    /// host's terminal showed it going out.
    PutBack(Shown),
}

/// What became of one recovery request.
#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryIssued {
    /// What became of it.
    pub decision: RecoveryDecision,
    /// The `recovery_requested` event.
    pub requested: EventRecord,
    /// The `recovery_executed` or `recovery_rejected` event.
    pub settled: EventRecord,
}

/// The supervision core: one printer, one store, one agent, one clock.
///
/// Built with [`Supervisor::new`], which answers a shared handle because the
/// expiry driver holds a weak reference to it: a bounded intervention expires
/// with nothing asking it to, and the driver is the thread that makes that so.
pub struct Supervisor {
    /// The printer. Private to this module, and named nowhere else.
    printer: Arc<dyn PrinterPort>,
    /// Durable state, one handle per aggregate.
    stores: Stores,
    /// External observations.
    vision: Arc<dyn VisionPort>,
    /// The supervising agent's harness.
    agent: Arc<dyn SupervisorPort>,
    /// The one time source.
    clock: Arc<dyn Clock>,
    /// The server configuration.
    config: CoreConfig,
    /// One supervision turn per print at a time.
    turns: TurnLocks,
    /// One resolution of which print a job or an alert is at a time.
    ///
    /// Finding the print the printer's job belongs to and finding the print an
    /// alert belongs to each read the open prints and may then write one, so
    /// two of them interleaved could each find none and each open one. They
    /// take this lock, under [`Supervisor::resolving_key`], for as long as that
    /// read and write take.
    resolving: TurnLocks,
    /// The one key [`Supervisor::resolving`] is held under.
    resolving_key: PrintId,
    /// One expiry of a print's interventions at a time.
    ///
    /// The expiry driver's sweep, a print's close-out and a start's
    /// reconciliation can each reach one intervention, and its restoration is
    /// issued before its outcome is settled, so two expiries interleaved would
    /// each put the value back.
    expiring: TurnLocks,
    /// One change of what the operator keeps of a print's settings, or one
    /// change of the agent's that they may refuse, at a time
    /// ([`crate::holds`]). Taken before [`Supervisor::expiring`], never under
    /// it.
    holding: TurnLocks,
    /// The settings the operator keeps for each print, once read.
    pub(crate) holds: Mutex<crate::holds::HoldWatch>,
    /// The newest report of the chamber's fans, while it is fresh.
    pub(crate) fans: Mutex<crate::fans::FanWatch>,
    /// One write to the spool ledger at a time.
    ///
    /// Every spool command, every settlement, every filament-change signal and
    /// every accounting of the printer's tallies reads the spools it charges
    /// and then writes them; two of them interleaved would each compute from
    /// the same figure and one of the two would be lost. They take this lock,
    /// under [`Supervisor::resolving_key`], for as long as that read and write
    /// take, and never take another lock while they hold it.
    spool_writes: TurnLocks,
    /// The prints this supervisor has itself seen printing or paused, or
    /// started: a print it closes out that is not among them ended while
    /// nothing was watching it.
    seen_running: Mutex<BTreeSet<PrintId>>,
    /// When, on the clock nothing steps, the agent last changed the machine
    /// on each print: absent until it is known, and `None` once it is known
    /// the agent never has.
    last_agent_action: Mutex<BTreeMap<PrintId, Option<AgentAction>>>,
    /// Both of the clock's readings as this supervisor started, which every
    /// instant a previous supervisor recorded is translated against once.
    started: ClockReading,
    /// The active interventions being counted down.
    deadlines: Deadlines,
    /// What reaches each print's running turn, and which prints have one.
    inboxes: Inboxes,
    /// The prints the detector paused and nobody has resumed yet.
    detector_pauses: Mutex<DetectorPauses>,
    /// Where each supervision turn's runs take their credentials from, once
    /// the composition root has installed it.
    turn_authority: std::sync::OnceLock<Arc<dyn TurnAuthority>>,
    /// What reads the failure detector's own record of the print, once the
    /// composition root has installed it.
    scoring_probe: std::sync::OnceLock<Arc<dyn crate::scoring::ScoringProbe>>,
    /// What makes the image every check is shown, once the composition root
    /// has installed it.
    pub(crate) check_images: std::sync::OnceLock<Arc<dyn crate::check_image::CheckImages>>,
    /// The prints whose running turn acknowledged its event by command, which
    /// is then not acknowledged again from the turn's answer.
    pub(crate) acknowledged_by_turn: Mutex<BTreeSet<PrintId>>,
    /// The prints whose running turn has asked for a pause or a cancel,
    /// shared with the access each turn's port is handed.
    pub(crate) stopped_by_turn: Arc<Mutex<BTreeSet<PrintId>>>,
    /// The prints whose running turn has had a pause or cancel carried out:
    /// taken by policy and done by the printer.
    pub(crate) stop_carried_out_by_turn: Arc<Mutex<BTreeSet<PrintId>>>,
    /// What the printer watch holds between its reads.
    pub(crate) watch: Mutex<WatchState>,
    /// Whether Z is trusted, which this supervisor starts out not doing.
    z_trust: Mutex<ZTrust>,
    /// What the last print's G-code laid down, by the print and the file
    /// position it was read to, so a recovery read does not read the file
    /// again while neither has moved.
    recovery_extents: Mutex<Option<RecoveryExtent>>,
    /// The prints a recovery moved the printer under while they were paused,
    /// and the `recovery_executed` event of the first that did.
    moved_while_paused: Mutex<BTreeMap<PrintId, printobserver_types::EventId>>,
    /// Every print's G-code index, built once per print for as long as this
    /// supervisor runs.
    gcode_indexes: crate::gcode_index::GcodeIndexes,
    /// When each print's check after it carried on — from a planned change
    /// or from a pause — began, on the clock nothing steps: its next scheduled
    /// check is one interval after it.
    pub(crate) checked_after_resume: Mutex<BTreeMap<PrintId, Duration>>,
    /// Each print's whole-frame reasons a check has already told its turn, by
    /// code: a later check given one again says only that it was told.
    pub(crate) told_fallbacks:
        Mutex<BTreeMap<PrintId, Vec<printobserver_supervisor_api::WholeFrameReasonCode>>>,
    /// When each print's last check's frame was captured: the check a whole
    /// frame, which shows no panel 3, is compared with.
    pub(crate) last_check_captured_at: Mutex<BTreeMap<PrintId, Timestamp>>,
    /// What this supervisor holds of each print's planned changes.
    pub(crate) planned_memos: Mutex<BTreeMap<PrintId, crate::planned::PlannedMemo>>,
    /// The prints a restart found open whose index the printer watch still
    /// owes a build from its first read of their job. Each is taken out as
    /// that build is asked, so a file that cannot be read is not read again
    /// on every round, and a print this supervisor started is never here.
    pub(crate) index_owed: Mutex<BTreeSet<PrintId>>,
    /// Where each print's job was first read paused at a planned change it
    /// has not reached, and when, on the clock nothing steps.
    pub(crate) paused_at_change: Mutex<BTreeMap<PrintId, (u64, Duration)>>,
    /// Where each print's job has stood since it reached the planned change
    /// it waits at, and since when, on the clock nothing steps.
    pub(crate) stood_at_change: Mutex<BTreeMap<PrintId, crate::planned::Stand>>,
    /// What the printer watch holds of each print's pauses.
    pub(crate) pauses: Mutex<BTreeMap<PrintId, crate::resumes::PauseMemo>>,
    /// Each print's printer stop, while one is open.
    pub(crate) printer_stops: Mutex<BTreeMap<PrintId, crate::printer_stop::OpenStop>>,
    /// The prints a printer stop is being recorded for now.
    pub(crate) stop_raising: Mutex<BTreeSet<PrintId>>,
    /// The prints a pause asked here holds, and whether a read has found the
    /// job pausing or paused since it was asked.
    pub(crate) pauses_asked: Mutex<BTreeMap<PrintId, crate::printer_stop::PauseAsked>>,
    /// What the printer said of its chamber and heatbreak, and each print's
    /// standing chamber settings and warnings.
    pub(crate) chamber: Mutex<crate::chamber::ChamberWatch>,
    /// Each print's speed in force through this program, the file nozzle
    /// target the speed rule last followed, and the speeds this supervisor
    /// sent and waits to see on the host's terminal ([`crate::nozzle_follow`]).
    pub(crate) nozzle_follow: Mutex<crate::nozzle_follow::NozzleWatch>,
    /// What stands of every open print's speed, flow and nozzle target, and
    /// what each print's resume owes it ([`crate::standing`]).
    pub(crate) standing: Mutex<crate::standing::StandingWatch>,
    /// The bed's height the printer last reported, while it stands.
    pub(crate) bed: Mutex<crate::bed::BedWatch>,
}

/// One print's G-code read to one file position, and what it laid down.
type RecoveryExtent = ((PrintId, i64), Option<PrintedExtent>);

/// When the agent last changed the machine on one print, as this supervisor
/// measures it.
#[derive(Debug, Clone, Copy)]
struct AgentAction {
    /// The reading of the clock nothing steps this supervisor counts on from.
    seen_at: Duration,
    /// How long before `seen_at` the change was made: nothing for one this
    /// supervisor made, and for one a previous supervisor recorded, how long
    /// it had been waited already as this one started.
    already: Duration,
}

impl core::fmt::Debug for Supervisor {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Supervisor")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Supervisor {
    /// Build a supervisor over the three ports and the stores, and start its
    /// expiry driver and the driver of what a resume puts back.
    ///
    /// Each driver is a thread of core's own holding a weak reference, so it
    /// stops of its own accord when the last handle to the supervisor is
    /// dropped. The expiry driver reads the injected clock and nothing else, which is what
    /// makes a bounded intervention expire with nothing asking it to.
    ///
    /// # Panics
    ///
    /// Panics when the operating system refuses to start either thread, which is
    /// a supervisor whose bounded interventions would never expire — the one
    /// state this crate must not come up in quietly.
    #[must_use]
    pub fn new(
        config: CoreConfig,
        printer: Arc<dyn PrinterPort>,
        stores: Stores,
        vision: Arc<dyn VisionPort>,
        agent: Arc<dyn SupervisorPort>,
        clock: Arc<dyn Clock>,
    ) -> Arc<Self> {
        let poll = config.expiry_poll;
        let started = ClockReading::of(clock.as_ref());
        let supervisor = Arc::new(Self {
            printer,
            stores,
            vision,
            agent,
            clock,
            config,
            turns: TurnLocks::default(),
            resolving: TurnLocks::default(),
            resolving_key: PrintId::new(),
            expiring: TurnLocks::default(),
            holding: TurnLocks::default(),
            holds: Mutex::new(crate::holds::HoldWatch::default()),
            fans: Mutex::new(crate::fans::FanWatch::default()),
            spool_writes: TurnLocks::default(),
            seen_running: Mutex::new(BTreeSet::new()),
            last_agent_action: Mutex::new(BTreeMap::new()),
            started,
            deadlines: Deadlines::default(),
            inboxes: Inboxes::default(),
            detector_pauses: Mutex::new(BTreeMap::new()),
            turn_authority: std::sync::OnceLock::new(),
            scoring_probe: std::sync::OnceLock::new(),
            check_images: std::sync::OnceLock::new(),
            acknowledged_by_turn: Mutex::new(BTreeSet::new()),
            stopped_by_turn: Arc::new(Mutex::new(BTreeSet::new())),
            stop_carried_out_by_turn: Arc::new(Mutex::new(BTreeSet::new())),
            watch: Mutex::new(WatchState::default()),
            z_trust: Mutex::new(ZTrust::Untrusted(
                crate::recovery::UNTRUSTED_AT_START.to_owned(),
            )),
            recovery_extents: Mutex::new(None),
            moved_while_paused: Mutex::new(BTreeMap::new()),
            gcode_indexes: crate::gcode_index::GcodeIndexes::default(),
            checked_after_resume: Mutex::new(BTreeMap::new()),
            told_fallbacks: Mutex::new(BTreeMap::new()),
            last_check_captured_at: Mutex::new(BTreeMap::new()),
            planned_memos: Mutex::new(BTreeMap::new()),
            index_owed: Mutex::new(BTreeSet::new()),
            paused_at_change: Mutex::new(BTreeMap::new()),
            stood_at_change: Mutex::new(BTreeMap::new()),
            pauses: Mutex::new(BTreeMap::new()),
            printer_stops: Mutex::new(BTreeMap::new()),
            stop_raising: Mutex::new(BTreeSet::new()),
            pauses_asked: Mutex::new(BTreeMap::new()),
            chamber: Mutex::new(crate::chamber::ChamberWatch::default()),
            nozzle_follow: Mutex::new(crate::nozzle_follow::NozzleWatch::default()),
            standing: Mutex::new(crate::standing::StandingWatch::default()),
            bed: Mutex::new(crate::bed::BedWatch::default()),
        });
        let weak: Weak<Self> = Arc::downgrade(&supervisor);
        std::thread::Builder::new()
            .name("printobserver-expiry".to_owned())
            .spawn(move || {
                while let Some(supervisor) = weak.upgrade() {
                    let _ = block_on(supervisor.sweep_expired());
                    block_on(supervisor.resume_due_detector_pauses());
                    drop(supervisor);
                    std::thread::sleep(poll);
                }
            })
            .expect("the expiry driver thread starts");
        // A thread of its own, because a putting back waits: for the printer
        // to take each command, and for a nozzle to heat before a faster
        // speed. Nothing the expiry driver does may wait on it.
        let weak: Weak<Self> = Arc::downgrade(&supervisor);
        std::thread::Builder::new()
            .name("printobserver-put-back".to_owned())
            .spawn(move || {
                while let Some(supervisor) = weak.upgrade() {
                    block_on(supervisor.run_put_backs());
                    drop(supervisor);
                    std::thread::sleep(poll);
                }
            })
            // llmlint: ignore[no_panics_on_recoverable_errors] suppressions.toml has the reason.
            .expect("the putting-back thread starts");
        supervisor
    }

    /// Install where every supervision turn's runs take their credentials
    /// from. The first installation stands; answers whether this one did.
    pub fn install_turn_authority(&self, authority: Arc<dyn TurnAuthority>) -> bool {
        self.turn_authority.set(authority).is_ok()
    }

    /// Install what reads the failure detector's own record of the print,
    /// which every round of periodic observations asks first. The first
    /// installation stands; answers whether this one did.
    pub fn install_scoring_probe(&self, probe: Arc<dyn crate::scoring::ScoringProbe>) -> bool {
        self.scoring_probe.set(probe).is_ok()
    }

    /// What reads the failure detector's own record of the print, when one is
    /// installed.
    pub(crate) fn scoring_probe(&self) -> Option<Arc<dyn crate::scoring::ScoringProbe>> {
        self.scoring_probe.get().cloned()
    }

    /// Whether Z is trusted, held for one read or write.
    pub(crate) fn z_trust_held(&self) -> MutexGuard<'_, ZTrust> {
        self.z_trust
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// What the last print's G-code was last read to lay down, held for one
    /// read or write.
    pub(crate) fn recovery_extents(&self) -> MutexGuard<'_, Option<RecoveryExtent>> {
        self.recovery_extents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The prints a recovery moved the printer under while they were paused,
    /// held for one read or write.
    pub(crate) fn moved_while_paused(
        &self,
    ) -> MutexGuard<'_, BTreeMap<PrintId, printobserver_types::EventId>> {
        self.moved_while_paused
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The issuer for one turn about one print, opened now, `handed_image`
    /// whether the turn is handed its event's image.
    pub(crate) fn open_turn(&self, print_id: PrintId, handed_image: bool) -> OpenedTurn {
        self.turn_authority
            .get()
            .map_or_else(NoAccess::opened, |authority| {
                authority.open(print_id, handed_image)
            })
    }

    /// Every print's G-code index.
    pub(crate) const fn gcode_indexes(&self) -> &crate::gcode_index::GcodeIndexes {
        &self.gcode_indexes
    }

    /// Durable state, one handle per aggregate.
    pub(crate) const fn stores(&self) -> &Stores {
        &self.stores
    }

    /// External observations.
    pub(crate) fn vision(&self) -> &Arc<dyn VisionPort> {
        &self.vision
    }

    /// The supervising agent's harness.
    pub(crate) fn agent(&self) -> &Arc<dyn SupervisorPort> {
        &self.agent
    }

    /// The one time source.
    pub(crate) fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// The server configuration this supervisor runs under.
    #[must_use]
    pub const fn config(&self) -> &CoreConfig {
        &self.config
    }

    /// One supervision turn per print at a time.
    pub(crate) const fn turns(&self) -> &TurnLocks {
        &self.turns
    }

    /// One expiry of a print's interventions at a time.
    pub(crate) const fn expiring(&self) -> &TurnLocks {
        &self.expiring
    }

    /// One change of what the operator keeps of a print's settings at a time.
    pub(crate) const fn holding(&self) -> &TurnLocks {
        &self.holding
    }

    /// Both of the clock's readings as this supervisor started.
    pub(crate) const fn started(&self) -> ClockReading {
        self.started
    }

    /// The active interventions being counted down.
    pub(crate) const fn deadlines(&self) -> &Deadlines {
        &self.deadlines
    }

    /// What reaches each print's running turn.
    pub(crate) const fn inboxes(&self) -> &Inboxes {
        &self.inboxes
    }

    /// The prints the detector paused and nobody has resumed yet.
    pub(crate) fn detector_pauses(&self) -> MutexGuard<'_, DetectorPauses> {
        self.detector_pauses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Wait until no other resolution of a print is running, then hold it.
    pub(crate) async fn resolving(&self) -> crate::turn_lock::TurnGuard<'_> {
        self.resolving.acquire(self.resolving_key).await
    }

    /// Wait until no other write to the spool ledger is running, then hold it.
    pub(crate) async fn spool_writes(&self) -> crate::turn_lock::TurnGuard<'_> {
        self.spool_writes.acquire(self.resolving_key).await
    }

    /// Record that this supervisor saw one print's job printing or paused.
    pub(crate) fn note_seen_running(&self, print_id: PrintId) {
        self.seen_running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(print_id);
    }

    /// Whether this supervisor saw one print's job printing or paused.
    pub(crate) fn was_seen_running(&self, print_id: PrintId) -> bool {
        self.seen_running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&print_id)
    }

    /// Record that the agent changed the machine on one print at a reading of
    /// the clock nothing steps.
    pub(crate) fn note_agent_action(&self, print_id: PrintId, at: Duration) {
        self.last_agents_actions().insert(
            print_id,
            Some(AgentAction {
                seen_at: at,
                already: Duration::ZERO,
            }),
        );
    }

    /// How long ago, on the clock nothing steps, the agent last changed the
    /// machine on one print, if it has.
    ///
    /// A print this supervisor has not seen the agent act on is read from its
    /// history once: the newest change the agent made that reached the machine,
    /// translated against the reading this supervisor took as it started, so
    /// that what is left of the interval when a supervisor restarts is waited
    /// out on the clock nothing steps. The time it had already been waited at
    /// that reading is kept as a span of its own rather than as a reading of
    /// that clock, whose origin may be later than the change: a host's
    /// monotonic clock starts near zero with the process. A change recorded
    /// after that reading — a wall clock stepped back across the restart — is
    /// taken as made the moment this supervisor started, which waits the whole
    /// interval rather than longer.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when the print's history could not be
    /// read, which the next request reads again.
    pub(crate) async fn since_last_agent_action(
        &self,
        print_id: PrintId,
    ) -> Result<Option<Duration>, CoreError> {
        let known = self.last_agents_actions().get(&print_id).copied();
        let last = if let Some(last) = known {
            last
        } else {
            let started = self.started;
            let recorded = self
                .recorded_agent_action(print_id)
                .await?
                .map(|at| AgentAction {
                    seen_at: started.elapsed,
                    already: started
                        .wall
                        .as_utc()
                        .signed_duration_since(*at.as_utc())
                        .to_std()
                        .unwrap_or_default(),
                });
            *self
                .last_agents_actions()
                .entry(print_id)
                .or_insert(recorded)
        };
        Ok(last.map(|action| {
            self.clock()
                .paced()
                .saturating_sub(action.seen_at)
                .saturating_add(action.already)
        }))
    }

    /// When the newest change the agent made to the machine on one print was
    /// recorded, if its history holds one.
    async fn recorded_agent_action(
        &self,
        print_id: PrintId,
    ) -> Result<Option<Timestamp>, CoreError> {
        let history = self
            .stores()
            .events
            .history(HistoryQuery {
                print_id,
                kinds: vec![
                    ActionRequestedPayload::kind(),
                    ActionExecutedPayload::kind(),
                ],
                since: None,
                until: None,
                limit: Some(MAX_HISTORY_LIMIT),
            })
            .await?;
        let executed: BTreeSet<ActionId> = history
            .iter()
            .filter_map(EventRecord::payload_as::<ActionExecutedPayload>)
            .filter_map(Result::ok)
            .map(|payload| payload.action_id)
            .collect();
        // Newest first, so the first change found is the newest.
        Ok(history.iter().find_map(|event| {
            let requested = event.payload_as::<ActionRequestedPayload>()?.ok()?;
            (executed.contains(&requested.action_id)
                && requested.actor.class() == ActorClass::Agent
                && changes_the_machine(requested.action.kind()))
            .then_some(event.received_at)
        }))
    }

    /// The agent's last change on each print, held for one read or write.
    fn last_agents_actions(&self) -> MutexGuard<'_, BTreeMap<PrintId, Option<AgentAction>>> {
        self.last_agent_action
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Read the printer's current state.
    ///
    /// A read rather than an action: it changes nothing at the machine, so it
    /// takes no policy decision and is outside the chokepoint's rule.
    ///
    /// What the printer said of its chamber and heatbreak on its push channel
    /// is read into the snapshot here ([`crate::chamber`]), so every read
    /// states them alike.
    pub(crate) async fn read_snapshot(&self) -> Result<PrinterSnapshot, PrinterError> {
        self.printer
            .snapshot()
            .await
            .map(|snapshot| self.with_chamber(snapshot))
    }

    /// Read the job the printer reports it is running.
    ///
    /// A read, for the same reason [`Supervisor::read_snapshot`] is.
    pub(crate) async fn read_job(&self) -> Result<JobSnapshot, PrinterError> {
        self.printer.job().await
    }

    /// Read what the printer knows of one file it holds.
    ///
    /// A read, for the same reason [`Supervisor::read_snapshot`] is.
    pub(crate) async fn read_file_facts(
        &self,
        file_name: FileName,
    ) -> Result<FileFacts, PrinterError> {
        self.printer.file_facts(file_name).await
    }

    /// Read the material each tool of one file was sliced for, tool 0 first.
    // llmlint: ignore-block[invalid_states_unrepresentable] suppressions.toml has the reason.
    pub(crate) async fn read_filament_types(
        &self,
        file_name: FileName,
    ) -> Result<Vec<Option<String>>, PrinterError> {
        // llmlint: ignore-end[invalid_states_unrepresentable]
        self.printer.filament_types(file_name).await
    }

    /// Read every file the printer holds that carries a print tally.
    ///
    /// A read, for the same reason [`Supervisor::read_snapshot`] is.
    pub(crate) async fn read_printed_files(&self) -> Result<Vec<FileFacts>, PrinterError> {
        self.printer.printed_files().await
    }

    /// Read what one file printed up to a byte position in it.
    ///
    /// A read, for the same reason [`Supervisor::read_snapshot`] is.
    pub(crate) async fn read_printed_extent(
        &self,
        file_name: FileName,
        position_bytes: i64,
    ) -> Result<Option<PrintedExtent>, PrinterError> {
        self.printer.printed_extent(file_name, position_bytes).await
    }

    /// Stream one file's whole G-code into a sink.
    ///
    /// A read, for the same reason [`Supervisor::read_snapshot`] is.
    pub(crate) async fn read_gcode(
        &self,
        file_name: FileName,
        sink: &mut dyn printobserver_printer_api::GcodeSink,
    ) -> Result<(), PrinterError> {
        self.printer.read_gcode(file_name, sink).await
    }

    /// Read where the print head is.
    ///
    /// A read, for the same reason [`Supervisor::read_snapshot`] is.
    pub(crate) async fn read_position(&self) -> Result<AxisPosition, PrinterError> {
        self.printer.read_position().await
    }

    /// Read the filament each tool is fed by one file's own moves, up to a
    /// byte position in it.
    ///
    /// A read, for the same reason [`Supervisor::read_snapshot`] is.
    pub(crate) async fn read_extruded_to(
        &self,
        file_name: FileName,
        position_bytes: i64,
    ) -> Result<Vec<ToolFilament>, PrinterError> {
        self.printer.extruded_to(file_name, position_bytes).await
    }

    /// Record the decision for one request, and — if it was accepted — issue it.
    ///
    /// **This is the one function of this crate that calls an action method of
    /// the printer port.** Every action, from every actor — the agent, an
    /// operator, the command line, a client — arrives here, and the decision is
    /// recorded before anything reaches the machine. A rejected request reaches
    /// no action method at all: the record of the rejection is the only thing
    /// that happens.
    ///
    /// `against` is the print the request was asked of, when it was asked of
    /// one.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when the decision or the execution could
    /// not be recorded. A failure at the printer is not an error here: it is
    /// recorded as [`ExecutionOutcome::Failed`] and answered in [`Issued`], so
    /// that a caller sees a request that was made and refused rather than a
    /// request that never happened.
    // Why: `suppressions.toml`, which is where this repository keeps the reason
    // for every suppression standing in the tree.
    #[expect(clippy::too_many_lines)]
    pub(crate) async fn issue_decided_action(
        &self,
        decided: Decided,
    ) -> Result<IssuedAs, CoreError> {
        let (request, decision, against) = match decided {
            Decided::Action {
                request,
                decision,
                against,
            } => (*request, decision, against),
            // The request is written down before anything reaches the machine.
            Decided::Recovery { requested, calls } => {
                let requested_event = self.write_recovery_request(&requested).await?;
                let decision = match calls {
                    Err(rejection) => RecoveryDecision::Rejected(rejection),
                    Ok(calls) => {
                        let (mut executed, mut first) = (Ok(()), true);
                        for call in calls {
                            executed = match call {
                                PortCall::ToolTarget { tool, target_c } => {
                                    self.printer.set_tool_target_c(tool, target_c).await
                                }
                                PortCall::BedTarget { target_c } => {
                                    self.printer.set_bed_target_c(target_c).await
                                }
                                PortCall::Fan { percent } => {
                                    self.printer.set_fan_percent(percent).await
                                }
                                PortCall::Command(command) => {
                                    self.printer.send_command(command).await
                                }
                            };
                            if executed.is_err() {
                                break;
                            }
                            first = false;
                        }
                        recovery_decision_of(requested.action.kind(), executed, first)
                    }
                };
                return self
                    .recovery_settled(*requested, requested_event, decision)
                    .await
                    .map(IssuedAs::Recovery);
            }
            Decided::ChamberFansBack { print_id } => {
                let mode = ChamberFanMode::Automatic;
                let command = ChamberCommand::Fans { mode };
                let ticket = self.await_chamber_command(command, ActorClass::System);
                let answered = self.printer.set_chamber_fan(mode).await;
                return Ok(IssuedAs::ChamberFansBack(
                    self.chamber_command_sent(
                        ticket,
                        &command,
                        answered,
                        print_id,
                        Unread::HostDecides,
                    )
                    .await
                    .went_through(),
                ));
            }
            // Done once the host's terminal shows it going out
            // ([`crate::resume_restore`]).
            Decided::PutBack { print_id, send } => {
                let sent = match send {
                    PutBack::ChamberTarget(target_c) => {
                        let command = ChamberCommand::Target { target_c };
                        let ticket = self.await_chamber_command(command, ActorClass::System);
                        let answered = self.printer.set_chamber_target_c(target_c).await;
                        self.chamber_command_sent(
                            ticket,
                            &command,
                            answered,
                            print_id,
                            Unread::TerminalOnly,
                        )
                        .await
                    }
                    PutBack::ChamberFans(mode) => {
                        let command = ChamberCommand::Fans { mode };
                        let ticket = self.await_chamber_command(command, ActorClass::System);
                        let answered = self.printer.set_chamber_fan(mode).await;
                        self.chamber_command_sent(
                            ticket,
                            &command,
                            answered,
                            print_id,
                            Unread::TerminalOnly,
                        )
                        .await
                    }
                    PutBack::Speed(percent) => {
                        let command = SettingCommand::Speed { percent };
                        self.expect_own_speed(percent / 100.0);
                        let ticket = self.await_setting(command);
                        let answered = self.printer.set_feedrate_factor(percent / 100.0).await;
                        let sent = self.setting_sent(ticket, &command, answered).await;
                        if sent == Shown::Sent {
                            self.note_speed_in_force(print_id, percent / 100.0);
                        }
                        sent
                    }
                    PutBack::Flow(percent) => {
                        let command = SettingCommand::Flow { percent };
                        let ticket = self.await_setting(command);
                        let answered = self.printer.set_flowrate_factor(percent / 100.0).await;
                        self.setting_sent(ticket, &command, answered).await
                    }
                    PutBack::Nozzle(target_c) => {
                        let command = SettingCommand::NozzleTarget { tool: 0, target_c };
                        let ticket = self.await_setting(command);
                        let answered = self.printer.set_tool_target_c(0, target_c).await;
                        self.setting_sent(ticket, &command, answered).await
                    }
                    PutBack::InputShaping(shaping) => {
                        let command = SettingCommand::InputShaping(shaping);
                        let ticket = self.await_setting(command);
                        let answered = self
                            .printer
                            .send_command(PrinterCommand::InputShaping(shaping))
                            .await;
                        self.setting_sent(ticket, &command, answered).await
                    }
                };
                return Ok(IssuedAs::PutBack(sent));
            }
        };
        // A close is asked of the record it names, which may have ended or may
        // not be the newest open one, so it is recorded against that record;
        // every other request binds where the store binds it.
        let actions = &self.stores.actions;
        let record = match (&request.action, against) {
            (PrintAction::ClosePrint { .. }, Some(print_id)) => {
                actions
                    .record_action_against(print_id, request.clone(), decision.clone())
                    .await?
            }
            _ => {
                actions
                    .record_action(request.clone(), decision.clone())
                    .await?
            }
        };
        let resume_check = matches!(request.action, PrintAction::Resume { .. })
            .then(|| self.take_resume_check(record.print_id))
            .flatten()
            .map(Box::new);
        if decision != PolicyDecision::Accepted {
            return Ok(IssuedAs::Action(Issued {
                record,
                executed: None,
                nozzle: None,
                resume_check,
            }));
        }
        let mut nozzle = None;
        let executed = match &request.action {
            // Noted before it is sent, so a read that finds it taken before
            // its answer is not read as somebody else's.
            PrintAction::Pause { .. } | PrintAction::Resume { .. } => {
                self.note_asking(record.print_id);
                let sent = if matches!(request.action, PrintAction::Pause { .. }) {
                    self.printer.pause().await
                } else {
                    self.printer.resume().await
                };
                if sent.is_err() {
                    self.note_asked_in_vain(record.print_id);
                }
                sent
            }
            PrintAction::Cancel { .. } => self.printer.cancel().await,
            PrintAction::StartPrint { file_name, .. } => {
                self.printer.start(file_name.clone()).await
            }
            // The nozzle follows the speed by the speed rule: heated before a
            // speed that needs it hotter, and only once it reads near its new
            // target; cooled after a speed that slows the print
            // ([`crate::nozzle_follow`]).
            PrintAction::SetFeedrateFactor { factor, actor, .. } => {
                self.expect_own_speed(*factor);
                self.expect_setting(Setting::Speed, factor * 100.0);
                let plan = self.nozzle_plan(record.print_id, *factor, None).await?;
                if let Some((to_c, _)) = plan.sends() {
                    self.expect_setting(Setting::Nozzle, to_c);
                }
                let (sped, cooled) = match plan.sends() {
                    Some((to_c, true)) => {
                        let heated = self.printer.set_tool_target_c(0, to_c).await;
                        match heated {
                            Err(error) => (Err(error), None),
                            Ok(()) => match self.nozzle_heated(to_c).await {
                                (true, _) => {
                                    (self.printer.set_feedrate_factor(*factor).await, None)
                                }
                                (false, read_c) => {
                                    if let Some(from_c) = plan.from_c {
                                        let _ = self.printer.set_tool_target_c(0, from_c).await;
                                    }
                                    (
                                        Err(PrinterError::NotSent {
                                            detail: crate::nozzle_follow::heat_wait_failure(
                                                &plan, to_c, read_c,
                                            ),
                                        }),
                                        None,
                                    )
                                }
                            },
                        }
                    }
                    Some((to_c, false)) => match self.printer.set_feedrate_factor(*factor).await {
                        Ok(()) => (Ok(()), Some(self.printer.set_tool_target_c(0, to_c).await)),
                        Err(error) => (Err(error), None),
                    },
                    None => (self.printer.set_feedrate_factor(*factor).await, None),
                };
                if sped.is_ok() {
                    self.stand_own_setting(
                        record.print_id,
                        Setting::Speed,
                        factor * 100.0,
                        actor.class(),
                    );
                    if let (Some((to_c, _)), None | Some(Ok(()))) = (plan.sends(), &cooled) {
                        self.stand_own_setting(
                            record.print_id,
                            Setting::Nozzle,
                            to_c,
                            ActorClass::System,
                        );
                    }
                    nozzle = Some(
                        self.speed_followed(record.print_id, *factor, &plan, cooled)
                            .await?,
                    );
                }
                sped
            }
            PrintAction::SetFlowrateFactor { factor, actor, .. } => {
                self.expect_setting(Setting::Flow, factor * 100.0);
                let set = self.printer.set_flowrate_factor(*factor).await;
                if set.is_ok() {
                    self.stand_own_setting(
                        record.print_id,
                        Setting::Flow,
                        factor * 100.0,
                        actor.class(),
                    );
                }
                set
            }
            PrintAction::SetToolTargetC {
                tool,
                target_c,
                actor,
                ..
            } => {
                if *tool == 0 {
                    self.expect_setting(Setting::Nozzle, *target_c);
                }
                let set = self.printer.set_tool_target_c(*tool, *target_c).await;
                if set.is_ok() && *tool == 0 {
                    self.stand_own_setting(
                        record.print_id,
                        Setting::Nozzle,
                        *target_c,
                        actor.class(),
                    );
                }
                set
            }
            PrintAction::SetBedTargetC { target_c, .. } => {
                self.printer.set_bed_target_c(*target_c).await
            }
            PrintAction::SetFanPercent { percent, .. } => {
                self.printer.set_fan_percent(*percent).await
            }
            // Each chamber command is done once the host's terminal shows it
            // going out, and failed when it shows it dropped
            // ([`crate::chamber`]).
            PrintAction::RestoreChamber { actor, .. }
            | PrintAction::SetChamberFan { actor, .. } => {
                let mut executed = Ok(());
                for command in self.chamber_commands_of(&request.action, record.print_id) {
                    let ticket = self.await_chamber_command(command, actor.class());
                    let answered = match command {
                        ChamberCommand::Target { target_c } => {
                            self.printer.set_chamber_target_c(target_c).await
                        }
                        ChamberCommand::Fans { mode } => self.printer.set_chamber_fan(mode).await,
                    };
                    executed = self
                        .chamber_command_sent(
                            ticket,
                            &command,
                            answered,
                            record.print_id,
                            Unread::HostDecides,
                        )
                        .await
                        .went_through();
                    if executed.is_err() {
                        break;
                    }
                }
                executed
            }
            // Acknowledging a failure is a decision about the print written into
            // its record, and asks nothing of the machine whatever the
            // disposition. Stopping a print is cancelling it, which the policy
            // grants each actor on its own: an acknowledgement that cancelled
            // would let an actor granted acknowledgements and not cancellation
            // stop a print all the same. Closing a record writes that record
            // and asks nothing of the machine either: what it does is done once
            // its execution is recorded ([`crate::closing`]).
            PrintAction::AcknowledgeFailure { .. } | PrintAction::ClosePrint { .. } => Ok(()),
        };
        let outcome = outcome_of(&executed);
        let record = self
            .stores
            .actions
            .record_execution(record.id, outcome)
            .await?;
        Ok(IssuedAs::Action(Issued {
            record,
            executed: Some(executed),
            nozzle,
            resume_check,
        }))
    }

    /// Read what the host sends around a pause and a resume of its own.
    pub(crate) async fn read_pause_scripts(
        &self,
    ) -> Result<printobserver_printer_api::PauseScripts, PrinterError> {
        self.printer.pause_scripts().await
    }

    /// Issue one print action through the chokepoint, answering what became
    /// of it.
    pub(crate) async fn issue_action(
        &self,
        request: ActionRequest,
        decision: PolicyDecision,
        against: Option<PrintId>,
    ) -> Result<Issued, CoreError> {
        match self
            .issue_decided_action(Decided::Action {
                request: Box::new(request),
                decision,
                against,
            })
            .await?
        {
            IssuedAs::Action(issued) => Ok(issued),
            // The chokepoint answers each request in its own kind, so this is
            // a chokepoint that has come apart from its callers.
            IssuedAs::Recovery(_) | IssuedAs::ChamberFansBack(_) | IssuedAs::PutBack(_) => {
                Err(CoreError::Unrepresentable {
                    detail: "a print action was answered as a recovery".to_owned(),
                })
            }
        }
    }
}
