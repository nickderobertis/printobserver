//! What the operator keeps of a print's settings.
//!
//! An operator who has set the speed, the fans or a heater the way they want
//! it can keep it for the rest of the print: the agent may then not change it
//! ([`RejectionReason::HeldByOperator`]). A hold sends nothing to the printer
//! and lasts until it is released or its print ends. It binds the agent alone:
//! what the operator asks for goes through, and so do a pause, a cancel, what a
//! resume puts back and a chamber restoration, which sends the fans the mode
//! they stand at.
//!
//! # A change still being timed
//!
//! A bounded change of the agent's still running on a setting when it is kept
//! stops being timed ([`InterventionOutcome::HeldByOperator`]): the setting
//! stays where it stood, and a release does not start the timer again. The
//! operator's own bounded changes go on being timed.
//!
//! # Where it is kept
//!
//! Every hold and release is a [`SettingHeldPayload`] in the print's history,
//! which is the only record of it: a server started while a print is open reads
//! its holds back from there.
//!
//! # The value
//!
//! What a kept setting stands at is what this supervisor holds as standing, or
//! what the printer reports; and where neither says, as after a restart, what
//! the hold recorded, followed by every change made through this program since.
//! With none of those it is absent rather than guessed. A change made on the
//! printer's own screen is seen only where the printer reports it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{MutexGuard, PoisonError};

use printobserver_printer_api::{Adjustable, ChamberFanMode, PrinterSnapshot};
use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::{
    EventId, EventKind, EventPayload, EventRecord, PrintId, Reported, Timestamp,
};

use crate::decision::adjustment;
use crate::error::CoreError;
use crate::gcode_index::{SetValue, SlicerPlan};
use crate::kinds::{
    ActionExecutedPayload, ActionRequestedPayload, InterventionExpiredPayload, SettingHeldPayload,
};
use crate::records::{
    ActionId, ActionKind, Actor, ActorClass, Intervention, InterventionId, InterventionOutcome,
    PrintAction, PrintRecord, RejectionReason,
};
use crate::standing::Setting;
use crate::store::{HistoryQuery, MAX_HISTORY_LIMIT};
use crate::supervisor::Supervisor;

/// What a kept setting stands at.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum HeldValue {
    /// The chamber's fans, on their own.
    Automatic,
    /// A speed, a flow or a fan, in percent.
    Percent(f64),
    /// A heater's target, in degrees Celsius.
    Celsius(f64),
}

impl HeldValue {
    /// The value an adjustment of one setting sets, `value` being in the unit
    /// the vocabulary sets it in.
    fn of(setting: Adjustable, value: f64) -> Self {
        match setting {
            Adjustable::Feedrate | Adjustable::Flowrate => Self::Percent(percent_of(value)),
            Adjustable::Fan | Adjustable::ChamberFan => Self::Percent(value),
            Adjustable::BedTarget | Adjustable::ToolTarget { .. } => Self::Celsius(value),
        }
    }

    /// The value a chamber fan mode is.
    const fn of_mode(mode: ChamberFanMode) -> Self {
        match mode {
            ChamberFanMode::Automatic => Self::Automatic,
            ChamberFanMode::Percent { percent } => Self::Percent(percent),
        }
    }
}

impl core::fmt::Display for HeldValue {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Automatic => formatter.write_str("auto"),
            Self::Percent(percent) => write!(formatter, "{percent}%"),
            Self::Celsius(celsius) => write!(formatter, "{celsius} C"),
        }
    }
}

impl Sample for HeldValue {
    fn sample_full() -> Self {
        Self::Automatic
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self::Percent(40.0), Self::Celsius(245.0)]
    }
}

/// A factor as the percentage it is, to the hundredth.
fn percent_of(factor: f64) -> f64 {
    (factor * 10_000.0).round() / 100.0
}

/// One setting the operator keeps for a print, as the print's context states
/// it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct HeldSetting {
    /// The setting.
    pub setting: Adjustable,
    /// What it stands at now, as far as printobserver knows; absent when it
    /// does not know. A change made on the printer's own screen may not be
    /// seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<HeldValue>,
}

impl core::fmt::Display for HeldSetting {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(formatter, "{}", self.setting)?;
        match self.value {
            Some(value) => write!(formatter, " {value}"),
            None => Ok(()),
        }
    }
}

impl Sample for HeldSetting {
    fn sample_full() -> Self {
        Self {
            setting: Adjustable::ChamberFan,
            value: Some(HeldValue::sample_full()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            setting: Adjustable::ChamberFan,
            value: None,
        }
    }
}

/// What the operator asks of one setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldChange {
    /// To keep it as it stands.
    Keep,
    /// To let it go again.
    Release,
}

/// What asking to keep or release a setting came to.
#[derive(Debug, Clone, PartialEq)]
pub enum HoldOutcome {
    /// It was recorded, as this.
    Recorded(SettingHeldPayload),
    /// It was refused, and nothing was recorded.
    Refused(RejectionReason),
}

/// One hold standing on one setting.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Hold {
    /// The `setting_held` event it was recorded as.
    event_id: EventId,
    /// When.
    at: Timestamp,
    /// What the setting stood at then, when that was known.
    value: Option<HeldValue>,
}

/// The holds standing on each open print, once read from its history.
#[derive(Debug, Default)]
pub(crate) struct HoldWatch {
    /// By print, and by the setting kept.
    prints: BTreeMap<PrintId, BTreeMap<Adjustable, Hold>>,
}

/// One recorded payload of a kind, when an event is one.
fn payload<P: EventPayload>(event: &EventRecord) -> Option<P> {
    event.payload_as::<P>()?.ok()
}

/// A value the printer reported, when it is one the reading may hold.
fn in_range(reported: Option<&Reported<f64>>) -> Option<f64> {
    reported
        .filter(|reported| !reported.out_of_range())
        .map(Reported::value)
}

/// The holds a print's `setting_held` events, newest first, leave standing.
fn standing_holds(events: &[EventRecord]) -> BTreeMap<Adjustable, Hold> {
    let mut holds = BTreeMap::new();
    for event in events.iter().rev() {
        let Some(said) = payload::<SettingHeldPayload>(event) else {
            continue;
        };
        if said.held {
            holds.insert(
                said.setting,
                Hold {
                    event_id: event.id,
                    at: event.received_at,
                    value: said.value,
                },
            );
        } else {
            holds.remove(&said.setting);
        }
    }
    holds
}

/// What a hold recorded, followed by every change of its setting the print's
/// events since — newest first — say went through, and by every bounded one
/// that was put back.
fn followed_since(setting: Adjustable, hold: &Hold, events: &[EventRecord]) -> Option<HeldValue> {
    let requested: BTreeMap<ActionId, PrintAction> = events
        .iter()
        .filter_map(payload::<ActionRequestedPayload>)
        .map(|asked| (asked.action_id, asked.action))
        .collect();
    let after = events
        .iter()
        .position(|event| event.id == hold.event_id)
        .unwrap_or(events.len());
    let mut value = hold.value;
    let mut timed: Option<(InterventionId, Option<HeldValue>)> = None;
    for event in events[..after].iter().rev() {
        if let Some(executed) = payload::<ActionExecutedPayload>(event)
            && let Some((changed, to)) = requested.get(&executed.action_id).and_then(adjustment)
            && changed == setting
        {
            if let Some(opened) = executed.intervention_id {
                // One that replaced another before it ended puts back what
                // stood before the first.
                timed = Some((opened, timed.map_or(value, |(_, before)| before)));
            }
            value = Some(HeldValue::of(setting, to));
        } else if let Some(ended) = payload::<InterventionExpiredPayload>(event)
            && ended.outcome == InterventionOutcome::Restored
            && let Some((opened, before)) = timed
            && opened == ended.intervention_id
        {
            value = before;
            timed = None;
        }
    }
    value
}

impl Supervisor {
    /// What the operator keeps of every print, held for one read or write.
    fn hold_watch(&self) -> MutexGuard<'_, HoldWatch> {
        self.holds.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The settings the operator keeps for one print, read from its history
    /// the first time they are asked for.
    pub(crate) async fn holds_of(
        &self,
        print_id: PrintId,
    ) -> Result<BTreeSet<Adjustable>, CoreError> {
        Ok(self.load_holds(print_id).await?.into_keys().collect())
    }

    /// Whether the operator keeps one setting of a print whose holds have
    /// been read.
    pub(crate) fn keeps(&self, print_id: PrintId, setting: Adjustable) -> bool {
        self.hold_watch()
            .prints
            .get(&print_id)
            .is_some_and(|holds| holds.contains_key(&setting))
    }

    /// Forget one print's holds, once it has closed.
    pub(crate) fn forget_holds(&self, print_id: PrintId) {
        self.hold_watch().prints.remove(&print_id);
    }

    /// One print's holds, read once.
    async fn load_holds(&self, print_id: PrintId) -> Result<BTreeMap<Adjustable, Hold>, CoreError> {
        if let Some(holds) = self.hold_watch().prints.get(&print_id) {
            return Ok(holds.clone());
        }
        let kinds = EventKind::new(SettingHeldPayload::KIND)
            .into_iter()
            .collect();
        let read = standing_holds(&self.events_since(print_id, kinds, None).await?);
        // A chamber fan speed kept before this server started is what restoring
        // the chamber and a resume put back.
        let fans = match read.get(&Adjustable::ChamberFan) {
            Some(hold) => {
                self.followed(print_id, Adjustable::ChamberFan, hold)
                    .await?
            }
            None => None,
        };
        let mut watch = self.hold_watch();
        if let Some(holds) = watch.prints.get(&print_id) {
            return Ok(holds.clone());
        }
        watch.prints.insert(print_id, read.clone());
        drop(watch);
        if let Some(HeldValue::Percent(percent)) = fans {
            self.chamber_fan_recorded(print_id, ChamberFanMode::Percent { percent });
        }
        Ok(read)
    }

    /// One print's events of some kinds since an instant, newest first.
    async fn events_since(
        &self,
        print_id: PrintId,
        kinds: Vec<EventKind>,
        since: Option<Timestamp>,
    ) -> Result<Vec<EventRecord>, CoreError> {
        Ok(self
            .stores()
            .events
            .history(HistoryQuery {
                print_id,
                kinds,
                since,
                until: None,
                limit: Some(MAX_HISTORY_LIMIT),
            })
            .await?)
    }

    /// What one hold recorded, followed by every change of its setting since.
    async fn followed(
        &self,
        print_id: PrintId,
        setting: Adjustable,
        hold: &Hold,
    ) -> Result<Option<HeldValue>, CoreError> {
        let kinds = [
            SettingHeldPayload::KIND,
            ActionRequestedPayload::KIND,
            ActionExecutedPayload::KIND,
            InterventionExpiredPayload::KIND,
        ]
        .into_iter()
        .filter_map(|kind| EventKind::new(kind).ok())
        .collect();
        let events = self.events_since(print_id, kinds, Some(hold.at)).await?;
        Ok(followed_since(setting, hold, &events))
    }

    /// What one setting stands at, as this supervisor holds it or the printer
    /// reports it.
    fn value_standing(
        &self,
        print_id: PrintId,
        setting: Adjustable,
        snapshot: Option<&PrinterSnapshot>,
        plan: Option<&SlicerPlan>,
    ) -> Option<HeldValue> {
        if setting == Adjustable::ChamberFan {
            return self.chamber_fan_known(print_id).map(HeldValue::of_mode);
        }
        let standing = Setting::of(setting)
            .and_then(|kept| self.standing_setting(print_id, kept, &[]))
            .map(|entry| match setting {
                Adjustable::ToolTarget { .. } => HeldValue::Celsius(entry.value),
                _ => HeldValue::Percent(percent_of(entry.value / 100.0)),
            });
        let reported = || {
            let snapshot = snapshot?;
            in_range(match setting {
                Adjustable::ChamberFan => None,
                Adjustable::Feedrate => snapshot.feedrate_factor.as_ref(),
                Adjustable::Flowrate => snapshot.flowrate_factor.as_ref(),
                Adjustable::Fan => snapshot.fan_percent.as_ref(),
                Adjustable::BedTarget => snapshot.bed.as_ref()?.target_c.as_ref(),
                Adjustable::ToolTarget { tool } => snapshot
                    .tools
                    .get(usize::try_from(tool).ok()?)?
                    .target_c
                    .as_ref(),
            })
        };
        let planned = || {
            let set: &SetValue = match setting {
                Adjustable::Fan => plan?.fan_percent.as_ref()?,
                Adjustable::Flowrate => plan?.flow_factor.as_ref()?,
                _ => return None,
            };
            set.changed.or(set.file)
        };
        standing.or_else(|| {
            reported()
                .or_else(planned)
                .map(|value| HeldValue::of(setting, value))
        })
    }

    /// The settings the operator keeps for one print, each with what it
    /// stands at now: none once the print has ended.
    pub(crate) async fn held_settings(
        &self,
        print: &PrintRecord,
        snapshot: Option<&PrinterSnapshot>,
        plan: Option<&SlicerPlan>,
    ) -> Result<Vec<HeldSetting>, CoreError> {
        if print.ended_at.is_some() {
            return Ok(Vec::new());
        }
        let mut held = Vec::new();
        for (setting, hold) in self.load_holds(print.id).await? {
            let value = match self.value_standing(print.id, setting, snapshot, plan) {
                Some(value) => Some(value),
                None => self.followed(print.id, setting, &hold).await?,
            };
            held.push(HeldSetting { setting, value });
        }
        Ok(held)
    }

    /// Whether one bounded change was the agent's, as its request records;
    /// one whose request is not found is taken for the agent's, so that a hold
    /// never lets a timer through.
    pub(crate) async fn asked_by_agent(
        &self,
        intervention: &Intervention,
    ) -> Result<bool, CoreError> {
        let kinds = EventKind::new(ActionRequestedPayload::KIND)
            .into_iter()
            .collect();
        let asked = self
            .events_since(intervention.print_id, kinds, Some(intervention.applied_at))
            .await?;
        Ok(asked
            .iter()
            .filter_map(payload::<ActionRequestedPayload>)
            .find(|request| request.action_id == intervention.action_id)
            .is_none_or(|request| request.actor.class() == ActorClass::Agent))
    }

    /// Stop timing every bounded change of the agent's still running on one
    /// setting, leaving the setting where it stands. The caller holds the
    /// print's holds and its expiries.
    async fn stop_agents_timers(
        &self,
        print_id: PrintId,
        setting: Adjustable,
    ) -> Result<(), CoreError> {
        for running in self.stores().actions.active_interventions(print_id).await? {
            if running.adjustable != setting || !self.asked_by_agent(&running).await? {
                continue;
            }
            self.settle(&running, InterventionOutcome::HeldByOperator)
                .await?;
            self.stop_counting_down(running.id);
            self.stand_untimed(print_id, running.id);
        }
        Ok(())
    }

    /// Keep one setting of a print for the operator, or release it.
    ///
    /// Sends nothing to the printer. A hold waits for a change of the agent's
    /// already being carried out, and is recorded over what it left.
    ///
    /// # Errors
    ///
    /// [`CoreError::NoSuchPrint`] for a print the store does not hold, and the
    /// store's own error when the hold could not be recorded.
    pub async fn hold_setting(
        &self,
        print_id: PrintId,
        actor: &Actor,
        setting: Adjustable,
        change: HoldChange,
        reason: String,
    ) -> Result<HoldOutcome, CoreError> {
        if actor.class() != ActorClass::Operator {
            return Ok(HoldOutcome::Refused(RejectionReason::ActorMayNotRequest {
                actor_class: actor.class(),
                action: ActionKind::HoldSetting,
            }));
        }
        let held = change == HoldChange::Keep;
        let _holding = self.holding().acquire(print_id).await;
        let _expiring = self.expiring().acquire(print_id).await;
        let Some(print) = self.stores().prints.print(print_id).await? else {
            return Err(CoreError::NoSuchPrint { print_id });
        };
        if print.ended_at.is_some() {
            return Ok(HoldOutcome::Refused(RejectionReason::NoActivePrint));
        }
        let kept = self.load_holds(print_id).await?.get(&setting).copied();
        // One the hold itself could not stop is stopped before the hold is let
        // go of, or the release would start it again.
        if kept.is_some() {
            self.stop_agents_timers(print_id, setting).await?;
        }
        let value = self.value_now(&print, setting, kept.as_ref()).await?;
        let payload = SettingHeldPayload {
            setting,
            held,
            reason,
            value,
        };
        let draft = self.draft_of(Some(print_id), crate::actions::source_of(actor), &payload)?;
        let event = self.stores().events.append_event(draft).await?;
        {
            let mut watch = self.hold_watch();
            let holds = watch.prints.entry(print_id).or_default();
            if held {
                holds.insert(
                    setting,
                    Hold {
                        event_id: event.id,
                        at: event.received_at,
                        value,
                    },
                );
            } else {
                holds.remove(&setting);
            }
        }
        if held {
            // The hold is recorded whether or not this could be: an expiry
            // reads the hold and sends nothing either way.
            let _ = self.stop_agents_timers(print_id, setting).await;
            if setting == Adjustable::ChamberFan {
                self.chamber_fan_kept(print_id);
            }
        }
        Ok(HoldOutcome::Recorded(payload))
    }

    /// What one setting of an open print stands at now, `kept` being the hold
    /// already on it.
    async fn value_now(
        &self,
        print: &PrintRecord,
        setting: Adjustable,
        kept: Option<&Hold>,
    ) -> Result<Option<HeldValue>, CoreError> {
        let snapshot = self.read_snapshot().await.ok();
        // The file's plan is read only where it is what says.
        let plan = if matches!(setting, Adjustable::Fan | Adjustable::Flowrate) {
            let job = self.read_job().await.ok();
            let active = self.stores().actions.active_interventions(print.id).await?;
            self.slicer_plan(print, job.as_ref(), &active).await?
        } else {
            None
        };
        match (
            self.value_standing(print.id, setting, snapshot.as_ref(), plan.as_ref()),
            kept,
        ) {
            (Some(value), _) => Ok(Some(value)),
            (None, Some(hold)) => self.followed(print.id, setting, hold).await,
            (None, None) => Ok(None),
        }
    }
}
