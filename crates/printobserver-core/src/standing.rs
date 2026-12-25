//! What stands of a print's speed, flow and nozzle target, and whose each is.
//!
//! A resume puts back what a stop may have reset ([`crate::resume_restore`]),
//! and what it puts back is what stands: for every setting, the one sent last,
//! whoever sent it. So each command `OctoPrint`'s terminal shows going out to
//! the printer — `M220` for the speed, `M221` for the flow, `M104` and `M109`
//! for tool 0's nozzle target ([`TerminalFact::Setting`]) — is kept for the
//! running print with whose it was, as the chamber's are ([`crate::chamber`]):
//!
//! * **the file's**, when the print's file holds that command and an earlier
//!   one of the same has not already been read as it — and, while the file has
//!   not been indexed, any command read while a print runs;
//! * **printobserver's**, as the agent's, an operator's or its own, when this
//!   supervisor sent it: one it sends is stood for its print as the host
//!   takes it, and the same line on the terminal is then read as nothing more;
//! * **a person's**, for every other command that went through `OctoPrint`.
//!
//! A person's change replaces the file's, and a later line of the file
//! replaces the person's, as it does at the printer. A value set on the
//! printer's own screen is not visible here and is never guessed.
//!
//! A bounded change stands until it ends: one that runs out while its print
//! stands still is held here, unended, until the print moves on
//! ([`Supervisor::defer_lapsed`]), and is then ended by the resume's putting
//! back.
//!
//! # What is remembered
//!
//! Nothing here is stored. A server started while a print is open knows only
//! what was sent since it started, and says so ([`Supervisor::restarted_during`]).

use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{MutexGuard, PoisonError};

use printobserver_printer_api::{
    Adjustable, CommandSent, InputShaping, PrinterError, SettingCommand,
};
use printobserver_types::{EventId, PrintId, Timestamp};

use crate::chamber::CommandOrigin;
use crate::error::CoreError;
use crate::kinds::ResumeRoute;
use crate::records::{ActorClass, Intervention, InterventionId};
use crate::supervisor::Supervisor;

/// How long a command this supervisor sent is waited for on the host's
/// terminal, so that its own line is not taken for somebody else's.
///
/// A wait for something a real socket delivers, so it is measured on the
/// host's own clock rather than the one supervision is driven by.
const OWN_SEEN_FOR: Duration = Duration::from_secs(30);

/// One setting a resume may put back beside the chamber's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Setting {
    /// The speed, in percent.
    Speed,
    /// The flow, in percent.
    Flow,
    /// Tool 0's nozzle target, in degrees Celsius.
    Nozzle,
}

impl Setting {
    /// The setting one adjustable is, when a resume puts it back.
    pub(crate) const fn of(adjustable: Adjustable) -> Option<Self> {
        match adjustable {
            Adjustable::Feedrate => Some(Self::Speed),
            Adjustable::Flowrate => Some(Self::Flow),
            Adjustable::ToolTarget { tool: 0 } => Some(Self::Nozzle),
            _ => None,
        }
    }

    /// The setting one command sets, and its value: a nozzle target only for
    /// tool 0.
    const fn of_command(command: &SettingCommand) -> Option<(Self, f64)> {
        match *command {
            SettingCommand::Speed { percent } => Some((Self::Speed, percent)),
            SettingCommand::Flow { percent } => Some((Self::Flow, percent)),
            SettingCommand::NozzleTarget { tool: 0, target_c } => Some((Self::Nozzle, target_c)),
            SettingCommand::NozzleTarget { .. } | SettingCommand::InputShaping(_) => None,
        }
    }

    /// The key one value of it is counted under among the file's own lines.
    fn key(self, value: f64) -> String {
        format!("{self:?}:{:.0}", value.round())
    }
}

/// One value of a setting, sent, with whose it was.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Entry {
    /// The value: a percentage, or degrees Celsius.
    pub(crate) value: f64,
    /// Whose it was.
    pub(crate) origin: CommandOrigin,
    /// The bounded change it is, while that stands.
    pub(crate) intervention: Option<InterventionId>,
}

/// What one print's supervision holds of its settings, each oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
struct PrintSettings {
    /// Every value sent, by setting, oldest first: the last stands.
    sent: BTreeMap<Setting, Vec<Entry>>,
    /// How many of each of the file's own lines have been read as the file's.
    file_read: BTreeMap<String, usize>,
}

/// A command this supervisor sent and expects to see on the host's terminal.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Expected {
    /// What it sets.
    setting: Setting,
    /// To what.
    value: f64,
    /// When, on the host's own clock, it stops being waited for.
    until: std::time::Instant,
}

/// A command a resume sent, waiting for the host's terminal to say what
/// became of it.
#[derive(Debug, Clone, PartialEq)]
struct Awaited {
    /// Which send this is.
    ticket: u64,
    /// What was sent.
    command: SettingCommand,
    /// What the terminal said, once it said anything.
    answer: Option<CommandSent>,
}

/// What `OctoPrint` was seen to do with one command sent through it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Shown {
    /// Its terminal showed the command going out.
    Sent,
    /// Its terminal showed it dropping the command, and why.
    Dropped(String),
    /// Its terminal showed neither within the wait, or could not be read.
    NotSeen(String),
    /// It refused the request itself, or did not answer it.
    Refused(PrinterError),
}

impl Shown {
    /// What the terminal said of a command called `named`.
    pub(crate) fn of(answer: CommandSent, named: &str) -> Self {
        match answer {
            CommandSent::Sent => Self::Sent,
            CommandSent::Dropped { why } => {
                Self::Dropped(format!("OctoPrint did not send {named}: {why}"))
            }
        }
    }

    /// Nothing seen of a command called `named` within `wait`, the push
    /// channel down when `unread`.
    pub(crate) fn not_seen(named: &str, wait: Duration, unread: bool) -> Self {
        Self::NotSeen(if unread {
            format!(
                "OctoPrint's terminal could not be read, its push channel being down, so whether \
                 {named} went out is not known"
            )
        } else {
            format!(
                "OctoPrint's terminal showed {named} neither going out nor dropped within {wait:?}"
            )
        })
    }

    /// The answer an ordinary action takes from it: only a command seen going
    /// out went through.
    pub(crate) fn went_through(self) -> Result<(), PrinterError> {
        match self {
            Self::Sent => Ok(()),
            Self::Dropped(detail) | Self::NotSeen(detail) => Err(PrinterError::NotSent { detail }),
            Self::Refused(error) => Err(error),
        }
    }
}

/// A putting back one print is owed by a resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Owed {
    /// The resume's `print_resumed`.
    pub(crate) resumed_event_id: EventId,
    /// Where it was resumed.
    pub(crate) route: ResumeRoute,
    /// Where the print is since the resume: whether the putting back may run.
    pub(crate) since: SinceResume,
    /// When the nozzle was first read ready since the resume.
    pub(crate) nozzle_ready_at: Option<Timestamp>,
}

/// Where a resumed print is, for the putting back it is owed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SinceResume {
    /// It has not moved on yet, so nothing is put back.
    Standing,
    /// It has carried on, at this instant, so the putting back may run.
    MovedOn(Timestamp),
    /// It carried on at this instant, and the putting back is running. The
    /// print is held to stand still until it is done, so a bounded change
    /// that runs out meanwhile is ended by it.
    PuttingBack(Timestamp),
}

/// What this supervisor holds of every open print's settings.
#[derive(Debug, Default)]
pub(crate) struct StandingWatch {
    /// Each open print's settings.
    prints: BTreeMap<PrintId, PrintSettings>,
    /// The commands this supervisor sent and has not yet seen go out.
    expected: Vec<Expected>,
    /// The commands a resume sent and is waiting on.
    awaited: Vec<Awaited>,
    /// The ticket the next send is given.
    next_ticket: u64,
    /// The prints that were open when this server started.
    restarted: BTreeSet<PrintId>,
    /// The bounded changes that ran out while their print stood still, by
    /// print, not yet ended.
    lapsed: BTreeMap<PrintId, Vec<Intervention>>,
    /// The putting back each print is owed.
    owed: BTreeMap<PrintId, Owed>,
    /// The record of a putting back that ran and could not be written down,
    /// by print, until a later round writes it.
    unwritten: BTreeMap<PrintId, crate::resume_restore::ResumeRestoredPayload>,
    /// The nozzle target each print held as its current stop began.
    stopped_target: BTreeMap<PrintId, f64>,
    /// The check each print's resume was decided on, until its answer takes
    /// it.
    checks: BTreeMap<PrintId, crate::resume_restore::ResumeCheck>,
}

/// Whether two values of one setting are the same, to the whole unit a host
/// sends them in.
fn same_value(left: f64, right: f64) -> bool {
    (left - right).abs() < 0.5
}

/// Whether two setting commands are the same command.
fn same_command(left: &SettingCommand, right: &SettingCommand) -> bool {
    match (left, right) {
        (SettingCommand::Speed { percent: a }, SettingCommand::Speed { percent: b })
        | (SettingCommand::Flow { percent: a }, SettingCommand::Flow { percent: b }) => {
            same_value(*a, *b)
        }
        (
            SettingCommand::NozzleTarget {
                tool: a_tool,
                target_c: a,
            },
            SettingCommand::NozzleTarget {
                tool: b_tool,
                target_c: b,
            },
        ) => a_tool == b_tool && same_value(*a, *b),
        (SettingCommand::InputShaping(a), SettingCommand::InputShaping(b)) => same_shaping(a, b),
        _ => false,
    }
}

/// Whether two input shaping commands set the same values.
fn same_shaping(left: &InputShaping, right: &InputShaping) -> bool {
    let close = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() < 0.01,
        (None, None) => true,
        _ => false,
    };
    left.axis == right.axis
        && left.shaper == right.shaper
        && close(left.frequency_hz, right.frequency_hz)
        && close(left.damping, right.damping)
}

/// The words a setting command is named by in a reason.
pub(crate) fn command_words(command: &SettingCommand) -> String {
    match command {
        SettingCommand::Speed { percent } => format!("the speed of {percent:.0}%"),
        SettingCommand::Flow { percent } => format!("the flow of {percent:.0}%"),
        SettingCommand::NozzleTarget { target_c, .. } => {
            format!("the nozzle target of {target_c:.0} C")
        }
        SettingCommand::InputShaping(_) => "the input shaping".to_owned(),
    }
}

impl Supervisor {
    /// What this supervisor holds of every print's settings, held for one read
    /// or write.
    fn standing(&self) -> MutexGuard<'_, StandingWatch> {
        self.standing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Say that printobserver is about to send one setting, which its own
    /// line on the host's terminal is then read as.
    pub(crate) fn expect_setting(&self, setting: Setting, value: f64) {
        let until = std::time::Instant::now() + OWN_SEEN_FOR;
        self.standing().expected.push(Expected {
            setting,
            value,
            until,
        });
    }

    /// Stand one value of a setting for a print, sent by `origin`.
    pub(crate) fn stand_setting(
        &self,
        print_id: PrintId,
        setting: Setting,
        value: f64,
        origin: CommandOrigin,
    ) {
        self.standing()
            .prints
            .entry(print_id)
            .or_default()
            .sent
            .entry(setting)
            .or_default()
            .push(Entry {
                value,
                origin,
                intervention: None,
            });
    }

    /// Stand one value printobserver sent for an actor of `class`.
    pub(crate) fn stand_own_setting(
        &self,
        print_id: PrintId,
        setting: Setting,
        value: f64,
        class: ActorClass,
    ) {
        self.stand_setting(print_id, setting, value, CommandOrigin::of(class));
    }

    /// Note that the latest value of one adjustable stood for a print is the
    /// bounded change `intervention`: it ends with it, and the bounded change
    /// it superseded is no longer one of its own.
    pub(crate) fn tag_intervention(
        &self,
        print_id: PrintId,
        adjustable: Adjustable,
        intervention: InterventionId,
    ) {
        let Some(setting) = Setting::of(adjustable) else {
            return;
        };
        let mut held = self.standing();
        let Some(entries) = held
            .prints
            .get_mut(&print_id)
            .and_then(|print| print.sent.get_mut(&setting))
        else {
            return;
        };
        let Some(last) = entries.pop() else {
            return;
        };
        entries.retain(|entry| entry.intervention.is_none());
        entries.push(Entry {
            intervention: Some(intervention),
            ..last
        });
    }

    /// The value standing for one setting of a print, leaving out the
    /// bounded changes `ending`, which are ending: the last sent of the rest.
    pub(crate) fn standing_setting(
        &self,
        print_id: PrintId,
        setting: Setting,
        ending: &[InterventionId],
    ) -> Option<Entry> {
        self.standing()
            .prints
            .get(&print_id)
            .and_then(|print| print.sent.get(&setting))
            .and_then(|entries| {
                entries
                    .iter()
                    .rev()
                    .find(|entry| {
                        entry
                            .intervention
                            .is_none_or(|held| !ending.contains(&held))
                    })
                    .copied()
            })
    }

    /// Whether one value stood for one setting of a print is the bounded
    /// change `intervention`.
    pub(crate) fn stands_as(
        &self,
        print_id: PrintId,
        setting: Setting,
        intervention: InterventionId,
    ) -> bool {
        self.standing()
            .prints
            .get(&print_id)
            .and_then(|print| print.sent.get(&setting))
            .is_some_and(|entries| {
                entries
                    .iter()
                    .any(|entry| entry.intervention == Some(intervention))
            })
    }

    /// Whether one setting of a print stood as one of `ending` alone: what
    /// is put back for it is then the value it replaced.
    pub(crate) fn stood_only_as(
        &self,
        print_id: PrintId,
        setting: Setting,
        ending: &[InterventionId],
    ) -> bool {
        self.standing()
            .prints
            .get(&print_id)
            .and_then(|print| print.sent.get(&setting))
            .is_some_and(|entries| {
                !entries.is_empty()
                    && entries.iter().all(|entry| {
                        entry
                            .intervention
                            .is_some_and(|held| ending.contains(&held))
                    })
            })
    }

    /// End the bounded changes `ending` of one print's settings: what each
    /// replaced stands again.
    pub(crate) fn end_standing(&self, print_id: PrintId, ending: &[InterventionId]) {
        if let Some(print) = self.standing().prints.get_mut(&print_id) {
            for entries in print.sent.values_mut() {
                entries.retain(|entry| {
                    entry
                        .intervention
                        .is_none_or(|held| !ending.contains(&held))
                });
            }
        }
    }

    /// Take one setting command the host sent or dropped: settle a command a
    /// resume is waiting on, read printobserver's own line as nothing more,
    /// and stand any other the host sent for the running print.
    ///
    /// # Errors
    ///
    /// The store's own error when the running print could not be read.
    pub(crate) async fn note_setting_command(
        &self,
        command: SettingCommand,
        sent: CommandSent,
    ) -> Result<(), CoreError> {
        {
            let mut held = self.standing();
            if let Some(awaited) = held.awaited.iter_mut().find(|awaited| {
                awaited.answer.is_none() && same_command(&awaited.command, &command)
            }) {
                awaited.answer = Some(sent);
                return Ok(());
            }
        }
        if sent != CommandSent::Sent {
            return Ok(());
        }
        let Some((setting, value)) = Setting::of_command(&command) else {
            return Ok(());
        };
        {
            let now = std::time::Instant::now();
            let mut held = self.standing();
            held.expected.retain(|expected| expected.until >= now);
            if let Some(at) = held.expected.iter().position(|expected| {
                expected.setting == setting && same_value(expected.value, value)
            }) {
                held.expected.remove(at);
                return Ok(());
            }
        }
        let Some(print) = self.running_print().await? else {
            return Ok(());
        };
        let origin = self.setting_origin(print.id, setting, value).await;
        self.stand_setting(print.id, setting, value, origin);
        Ok(())
    }

    /// Whose one setting command the printer was sent is, when printobserver
    /// did not send it: the file's when the print's file holds it and has not
    /// already been read as having sent every one of it, a person's otherwise.
    /// While the file has not been indexed, the file's.
    async fn setting_origin(
        &self,
        print_id: PrintId,
        setting: Setting,
        value: f64,
    ) -> CommandOrigin {
        let Some(index) = self.print_gcode_index(print_id).await else {
            return CommandOrigin::File;
        };
        let in_file = match setting {
            Setting::Speed => index.speed_lines(value),
            Setting::Flow => index.flow_lines(value),
            Setting::Nozzle => index.nozzle_lines(value),
        };
        let mut held = self.standing();
        let read = held
            .prints
            .entry(print_id)
            .or_default()
            .file_read
            .entry(setting.key(value))
            .or_default();
        if *read < in_file {
            *read += 1;
            CommandOrigin::File
        } else {
            CommandOrigin::Operator
        }
    }

    /// Say that a resume is about to send one setting command, answering the
    /// ticket [`Self::setting_sent`] waits on.
    pub(crate) fn await_setting(&self, command: SettingCommand) -> u64 {
        let mut held = self.standing();
        let ticket = held.next_ticket;
        held.next_ticket = held.next_ticket.wrapping_add(1);
        held.awaited.push(Awaited {
            ticket,
            command,
            answer: None,
        });
        ticket
    }

    /// What became of one setting command a resume sent: the host's own
    /// refusal when its endpoint refused it, and otherwise what its terminal
    /// showed within the wait — going out, dropped with its reason, or
    /// nothing at all, which is no command sent. The host accepting it is
    /// never enough: while the push channel is down there is no terminal to
    /// show it going out, so it is not sent unless the channel comes back
    /// within the wait and shows it.
    pub(crate) async fn setting_sent(
        &self,
        ticket: u64,
        command: &SettingCommand,
        answered: Result<(), PrinterError>,
    ) -> Shown {
        if let Err(refused) = answered {
            self.standing().awaited.retain(|held| held.ticket != ticket);
            return Shown::Refused(refused);
        }
        let started = std::time::Instant::now();
        let wait = self.config().chamber_sent_wait;
        loop {
            // Read before the standing lock is taken, never under it.
            let channel_down = self.watch_state().channel_is_down();
            let answer = {
                let mut held = self.standing();
                let at = held.awaited.iter().position(|held| held.ticket == ticket);
                match at.and_then(|at| held.awaited[at].answer.clone().map(|answer| (at, answer))) {
                    Some((at, answer)) => {
                        held.awaited.remove(at);
                        Some(answer)
                    }
                    None if started.elapsed() >= wait => {
                        held.awaited.retain(|held| held.ticket != ticket);
                        return Shown::not_seen(&command_words(command), wait, channel_down);
                    }
                    None => None,
                }
            };
            match answer {
                Some(answer) => return Shown::of(answer, &command_words(command)),
                None => {
                    if crate::delay::Delay::new(Duration::from_millis(50))
                        .await
                        .is_err()
                    {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        }
    }

    /// Note every print open as this server starts: what was set before it
    /// started is not known here.
    pub(crate) fn note_restarted_during(&self, print_ids: impl IntoIterator<Item = PrintId>) {
        self.standing().restarted.extend(print_ids);
    }

    /// Whether this server started while a print was open, so what was set
    /// before it started is not known.
    pub(crate) fn restarted_during(&self, print_id: PrintId) -> bool {
        self.standing().restarted.contains(&print_id)
    }

    /// Hold a bounded change that ran out while its print stood still,
    /// unended, until the print moves on.
    pub(crate) fn defer_lapsed(&self, intervention: Intervention) {
        let mut held = self.standing();
        let lapsed = held.lapsed.entry(intervention.print_id).or_default();
        if !lapsed.iter().any(|held| held.id == intervention.id) {
            lapsed.push(intervention);
        }
    }

    /// The bounded changes of one print that ran out while it stood still.
    pub(crate) fn lapsed_of(&self, print_id: PrintId) -> Vec<Intervention> {
        self.standing()
            .lapsed
            .get(&print_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Take the bounded changes of one print that ran out while it stood
    /// still, to end them.
    pub(crate) fn take_lapsed(&self, print_id: PrintId) -> Vec<Intervention> {
        self.standing().lapsed.remove(&print_id).unwrap_or_default()
    }

    /// Note the nozzle target one print held as its stop began, once.
    pub(crate) fn note_stopped_target(&self, print_id: PrintId, target_c: f64) {
        if target_c > 0.0 {
            self.standing()
                .stopped_target
                .entry(print_id)
                .or_insert(target_c);
        }
    }

    /// The nozzle target one print held as its stop began, when it was read.
    pub(crate) fn stopped_target(&self, print_id: PrintId) -> Option<f64> {
        self.standing().stopped_target.get(&print_id).copied()
    }

    /// Note that a resume owes one print a putting back.
    pub(crate) fn owe_put_back(
        &self,
        print_id: PrintId,
        resumed_event_id: EventId,
        route: ResumeRoute,
    ) {
        let mut held = self.standing();
        held.owed.insert(
            print_id,
            Owed {
                resumed_event_id,
                route,
                since: SinceResume::Standing,
                nozzle_ready_at: None,
            },
        );
    }

    /// The putting back one print is owed, when it is owed one.
    pub(crate) fn owed_put_back(&self, print_id: PrintId) -> Option<Owed> {
        self.standing().owed.get(&print_id).copied()
    }

    /// Note that one print owed a putting back carried on at `moved_on_at`,
    /// so it may run, answering whether that was not known before.
    pub(crate) fn put_back_ready(&self, print_id: PrintId, moved_on_at: Timestamp) -> bool {
        let mut held = self.standing();
        let Some(owed) = held
            .owed
            .get_mut(&print_id)
            .filter(|owed| owed.since == SinceResume::Standing)
        else {
            return false;
        };
        owed.since = SinceResume::MovedOn(moved_on_at);
        true
    }

    /// Note that the nozzle was read ready at `at`, for a print owed a putting
    /// back whose nozzle was not read ready before.
    pub(crate) fn note_nozzle_ready(&self, print_id: PrintId, at: Timestamp) {
        if let Some(owed) = self.standing().owed.get_mut(&print_id) {
            owed.nozzle_ready_at.get_or_insert(at);
        }
    }

    /// Stand the bounded change `intervention` as the operator's own value,
    /// no longer timed and no longer owed an ending.
    pub(crate) fn stand_untimed(&self, print_id: PrintId, intervention: InterventionId) {
        let mut held = self.standing();
        if let Some(print) = held.prints.get_mut(&print_id) {
            for entry in print.sent.values_mut().flatten() {
                if entry.intervention == Some(intervention) {
                    entry.intervention = None;
                    entry.origin = CommandOrigin::Operator;
                }
            }
        }
        if let Some(lapsed) = held.lapsed.get_mut(&print_id) {
            lapsed.retain(|held| held.id != intervention);
        }
    }

    /// Begin every putting back that may run now, each with when its print
    /// carried on. It stays owed until [`Self::end_put_back`].
    pub(crate) fn begin_ready_put_backs(&self) -> Vec<(PrintId, Owed, Timestamp)> {
        self.standing()
            .owed
            .iter_mut()
            .filter_map(|(print_id, owed)| {
                let SinceResume::MovedOn(at) = owed.since else {
                    return None;
                };
                owed.since = SinceResume::PuttingBack(at);
                Some((*print_id, *owed, at))
            })
            .collect()
    }

    /// End the putting back one resume owed, once no bounded change that ran
    /// out during it is left: those still to end are answered, and it is over
    /// when none is. Both under one lock, so none is left behind. A change
    /// that ran out over a print `stopped` again is that stop's to end, and a
    /// later resume's putting back is left owed.
    pub(crate) fn end_put_back(
        &self,
        print_id: PrintId,
        resumed_event_id: EventId,
        ending: &[InterventionId],
        stopped: bool,
    ) -> Vec<Intervention> {
        let mut held = self.standing();
        let current = held
            .owed
            .get(&print_id)
            .is_some_and(|owed| owed.resumed_event_id == resumed_event_id);
        let mut taken = held.lapsed.remove(&print_id).unwrap_or_default();
        if stopped || !current {
            let (ended, left): (Vec<_>, Vec<_>) = taken
                .into_iter()
                .partition(|lapsed| ending.contains(&lapsed.id));
            taken = ended;
            if !left.is_empty() {
                held.lapsed.insert(print_id, left);
            }
        }
        if taken.is_empty() && current {
            held.owed.remove(&print_id);
        }
        taken
    }

    /// Have a putting back that could not run be run again on the next round.
    pub(crate) fn owe_again(&self, print_id: PrintId, resumed_event_id: EventId) {
        if let Some(owed) = self.standing().owed.get_mut(&print_id)
            && owed.resumed_event_id == resumed_event_id
            && let SinceResume::PuttingBack(at) = owed.since
        {
            owed.since = SinceResume::MovedOn(at);
        }
    }

    /// Keep the record of a putting back that ran and could not be written
    /// down, so the next round writes it rather than sending it all again.
    pub(crate) fn keep_unwritten(
        &self,
        print_id: PrintId,
        payload: crate::resume_restore::ResumeRestoredPayload,
    ) {
        self.standing().unwritten.insert(print_id, payload);
    }

    /// Take every record of a putting back still to be written down.
    pub(crate) fn take_unwritten(
        &self,
    ) -> Vec<(PrintId, crate::resume_restore::ResumeRestoredPayload)> {
        core::mem::take(&mut self.standing().unwritten)
            .into_iter()
            .collect()
    }

    /// Forget the stop a print stood still for, once it has moved on.
    pub(crate) fn forget_stopped_target(&self, print_id: PrintId) {
        self.standing().stopped_target.remove(&print_id);
    }

    /// Keep the check one print's resume was decided on, for its answer.
    pub(crate) fn keep_resume_check(
        &self,
        print_id: PrintId,
        check: crate::resume_restore::ResumeCheck,
    ) {
        self.standing().checks.insert(print_id, check);
    }

    /// Take the check one print's resume was decided on.
    pub(crate) fn take_resume_check(
        &self,
        print_id: PrintId,
    ) -> Option<crate::resume_restore::ResumeCheck> {
        self.standing().checks.remove(&print_id)
    }

    /// Forget one print's settings, once it has closed.
    pub(crate) fn forget_standing(&self, print_id: PrintId) {
        let mut held = self.standing();
        held.prints.remove(&print_id);
        held.restarted.remove(&print_id);
        held.lapsed.remove(&print_id);
        held.owed.remove(&print_id);
        held.stopped_target.remove(&print_id);
        held.checks.remove(&print_id);
    }
}
