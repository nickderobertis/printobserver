//! The loop: one normalized event becomes one supervised turn.
//!
//! The order is the contract. **The store's event append is the first thing the
//! loop does**, before the image is written, before the printer is read and
//! before a supervision turn is run, so that a failure of any of those is
//! recorded against an event that is already in the history. The one failure
//! that cannot be covered that way is the append itself: the store is where the
//! record lives, so when the append fails there is nowhere to record it. The
//! loop then calls no other port for that event, answers the store's own error
//! to its caller rather than swallowing it, and goes on to handle the next
//! event. Losing the alert that way is an availability failure; acting on the
//! printer with no record behind it would be a safety one, and this crate takes
//! the first over the second.
//!
//! # Context reads gather the print's current state
//!
//! A turn reads its print's context by running the command
//! [`CoreConfig::context_command_for`](crate::CoreConfig::context_command_for)
//! names, and that command reads it back through [`Supervisor::context`]. Each
//! read gathers the current printer, job and interventions, even while a turn
//! is running, so an operator's completed action is visible immediately. The
//! turn's event and situation still describe what prompted it; a look
//! ([`crate::look`]) also takes a fresh camera frame.
//!
//! # Everything a check decides from is in its prompt
//!
//! A turn is handed its print's facts — the context read as it begins, its
//! events cut to those since the agent last answered
//! ([`crate::context::turn_facts`]) — and the check's image of the
//! event's frame ([`crate::check_image`]), so a quiet check needs no command to
//! decide. Its answer's disposition is its acknowledgement: a turn that
//! acknowledged nothing by command has its event acknowledged from its answer,
//! as the agent in that turn's session, with the answer's `why` as the reason.
//!
//! # One agent per print
//!
//! [`Supervisor::receive_event`] writes an event down and claims its print's
//! turn, or — when a turn is already running for that print — hands the event
//! to that turn through the print's inbox ([`crate::inbox`]), where its next
//! look takes it. [`Supervisor::run_supervision`] runs a claimed turn and then
//! one more, in the same session, for whatever arrived during it that it never
//! took. A print that has ended starts no turn at all, and its inbox is
//! released with whatever was still waiting in it.

use crate::records::{AcknowledgementDisposition, Actor, PrintAction, PrintRecord};
use crate::store::{EventDraft, HistoryQuery, ImageLookup};
use printobserver_printer_api::{JobSnapshot, PrinterState};
use printobserver_supervisor_api::{AgentAssessment, Disposition, SessionPhase};
use printobserver_supervisor_api::{SupervisionSessionOpenedPayload, TurnRequest, TurnSituation};
use printobserver_types::EventId;
use printobserver_types::{EventBody, EventRecord, ImageRef, PrintId, Timestamp};
use printobserver_vision_api::NormalizedAlert;

use crate::check_image::{ImageUse, Measured, captured_at_of};
use crate::context::{AgentContext, PrintContext, Since, newer_than};
use crate::error::CoreError;
use crate::inbox::{AlertCameraFrame, Arrival};
use crate::kinds::{
    AgentAssessmentPayload, AgentStopUnactedPayload, PortFailurePayload, PortFailureSite,
    TurnCheckImage, system_source,
};
use crate::listing::{self, ObservedJob, reached_reason};
use crate::look::Frame;
use crate::supervisor::Supervisor;
use crate::watch::{concerns_its_end, noticed_of};

/// One event written down, and the turn it claimed, when it claimed one.
#[derive(Debug, Clone, PartialEq)]
pub struct Received {
    /// The event, as the store holds it.
    pub event: EventRecord,
    /// The turn it claimed: absent when it belongs to no print, to a print that
    /// has ended, or was handed to the turn already running for its print.
    pub turn: Option<PendingTurn>,
}

/// What became of one turn.
enum Supervised {
    /// It ran, and the printer was not in a terminal state.
    Ran,
    /// It ran, and the printer reported this terminal state.
    Terminal(PrinterState),
    /// The print had ended by the time the turn held it, so nothing ran.
    Ended,
}

/// A turn one event claimed, to be run by [`Supervisor::run_supervision`].
#[derive(Debug, Clone, PartialEq)]
pub struct PendingTurn {
    /// The print the turn is about.
    print: PrintRecord,
    /// The event that claimed it.
    arrival: Arrival,
    /// What was handed to the print before that event and never taken,
    /// oldest first.
    earlier: Vec<Arrival>,
}

impl PendingTurn {
    /// The turn one arrival claimed, after what was handed over before it.
    pub(crate) const fn new(print: PrintRecord, arrival: Arrival, earlier: Vec<Arrival>) -> Self {
        Self {
            print,
            arrival,
            earlier,
        }
    }
}

/// The print an alert belongs to, and whether resolving it opened one.
enum Resolution {
    /// The alert is about no print.
    NoPrint,
    /// A print this system already held.
    Existing(PrintRecord),
    /// A print opened for it now, which is owed its `print_started`.
    Opened(PrintRecord),
}

impl Resolution {
    /// The print, however it was found.
    const fn print(&self) -> Option<&PrintRecord> {
        match self {
            Self::NoPrint => None,
            Self::Existing(print) | Self::Opened(print) => Some(print),
        }
    }
}

/// The states a print does not carry on from.
///
/// Read off the printer's own reported state rather than inferred from a
/// notification's wording: the machine is the authority on whether it is still
/// printing.
pub const TERMINAL_STATES: [PrinterState; 3] = [
    PrinterState::Operational,
    PrinterState::Error,
    PrinterState::Offline,
];

/// What an alert's three-panel image says of its first panel's frame: the
/// printer's camera's, taken as the alert arrived, rather than the detector's
/// picture the event carries.
pub const ALERT_CAMERA_FRAME_NOTE: &str = "panel 1 is the printer's camera's own frame, taken as the detector's alert arrived, not the detector's picture";

impl Supervisor {
    /// Handle one normalized event, from the store's own append to the turn.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when the **initial event append** fails,
    /// which is the one failure this loop cannot record anywhere; no other port
    /// is called for that event, and a later event whose append succeeds is
    /// handled to completion. Every other port failure this loop reaches is
    /// recorded against the event rather than answered here — except the
    /// writes that come after the event is already in the history and are
    /// owed the spool ledger: a new print's `print_started`, and what a
    /// filament-change signal the alert relays charges and marks. Those are
    /// answered as the store's own error, the alert itself already written.
    pub async fn handle_event(&self, alert: NormalizedAlert) -> Result<EventRecord, CoreError> {
        let received = self.receive_event(alert).await?;
        if let Some(turn) = received.turn {
            Box::pin(self.run_supervision(turn)).await?;
        }
        Ok(received.event)
    }

    /// Write one normalized event down, and say whether it needs a turn of
    /// its own.
    ///
    /// The first half of [`Supervisor::handle_event`], for a caller that runs
    /// the turn somewhere else so that the next event can be written down
    /// while this one's turn is still running. An event for a print whose turn
    /// is already running is handed to that turn and answers no turn of its
    /// own: one agent per print, and what arrives reaches the agent already
    /// watching it.
    ///
    /// # Errors
    ///
    /// Exactly as [`Supervisor::handle_event`]'s.
    pub async fn receive_event(&self, alert: NormalizedAlert) -> Result<Received, CoreError> {
        let resolution = self.resolve_print(&alert).await?;
        let draft = EventDraft {
            print_id: resolution.print().map(|record| record.id),
            source: alert.source.clone(),
            received_at: alert.received_at,
            body: alert.body.clone(),
            raw: Some(alert.raw.clone()),
        };
        let event = self
            .stores()
            .events
            .append_event(draft)
            .await
            .map_err(CoreError::Store)?;
        let print = match resolution {
            Resolution::NoPrint => return Ok(Received { event, turn: None }),
            Resolution::Existing(print) => print,
            // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
            Resolution::Opened(print) => {
                self.record_print_started(print.id, print.file_name.clone(), None, None, None)
                    .await?;
                print
            }
        };
        if alert.detection.is_some() {
            // The detector flagged this print, which its status says from now on.
            self.note_flagged(print.id);
        }
        // Named before the picture is fetched: a host slow to answer would
        // leave the pause standing long enough to be recorded as somebody
        // else's. A store that cannot say whether the print waits at a planned
        // change is answered below, once the picture is written.
        if let Some(detection) = alert.detection
            && detection.paused_the_print
            && print.ended_at.is_none()
            && matches!(self.turns_allowed(print.id).await, Ok(true))
        {
            self.note_held(
                print.id,
                Some(crate::resumes::Over::detector(detection.warning, event.id)),
                false,
            );
        }
        let (image, frame_captured_at) = self
            .write_image(&print, &event, alert.image_url.clone())
            .await
            .map_or((None, None), |(image, at)| (Some(image), Some(at)));
        if print.ended_at.is_some() {
            return Ok(Received { event, turn: None });
        }
        if let Some(signal) = alert.signal {
            self.handle_signal(&print, signal, alert.kind()).await?;
        }
        // A print waiting at a planned change is given no turn, whatever
        // arrives: the person at the printer is finishing the change.
        if !self.turns_allowed(print.id).await? {
            return Ok(Received { event, turn: None });
        }
        let mut carried = event.clone();
        carried.image = image.or(carried.image);
        if let Some(detection) = alert.detection
            && detection.paused_the_print
        {
            self.note_detector_pause(print.id, event.id, detection);
        }
        let camera_frame = if alert.detection.is_some() && carried.image.is_some() {
            self.alert_camera_frame(&print, &event).await
        } else {
            AlertCameraFrame::NotAsked
        };
        let arrival = Arrival {
            event: carried,
            detection: alert.detection,
            frame_captured_at,
            camera_frame,
        };
        let turn = self
            .inboxes()
            .claim_or_hand_over(print.id, arrival.clone())
            .then(|| PendingTurn::new(print, arrival, Vec::new()));
        Ok(Received { event, turn })
    }

    /// Run the turn one received event claimed, and one more for whatever
    /// arrived during it that it never took, until nothing is left.
    ///
    /// The detector's pause the agent adjusted the print under is resumed as
    /// each turn ends, when its grace has not already resumed it.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when a turn's outcome could not be
    /// recorded; a turn that fails is recorded rather than answered.
    pub async fn run_supervision(&self, turn: PendingTurn) -> Result<(), CoreError> {
        let PendingTurn {
            print,
            arrival,
            earlier,
        } = turn;
        let mut next = Some((arrival, earlier));
        while let Some((arrival, earlier)) = next {
            let supervised = Box::pin(self.supervise(&print, &arrival, earlier)).await;
            if !matches!(supervised, Ok(Supervised::Ended)) {
                self.resume_adjusted_detector_pause(print.id).await;
            }
            match supervised {
                Ok(Supervised::Ran) => {}
                Ok(Supervised::Ended) => {
                    self.inboxes().release(print.id);
                    self.forget_detector_pause(print.id);
                    return Ok(());
                }
                Ok(Supervised::Terminal(state)) => {
                    self.inboxes().release(print.id);
                    let _turn = self.turns().acquire(print.id).await;
                    return self
                        .close_out_print(print.id, &state, &reached_reason(&state), None)
                        .await
                        .map(drop);
                }
                Err(error) => {
                    self.inboxes().release(print.id);
                    return Err(error);
                }
            }
            next = self
                .inboxes()
                .next_or_release(print.id)
                .and_then(|mut left| left.pop().map(|latest| (latest, left)));
        }
        Ok(())
    }

    /// The print an alert belongs to, opened if this system has not seen it.
    ///
    /// Correlated on the provider's own identifier the alert carries beside its
    /// body, and never on the body by kind: which provider raised the alert is
    /// the adapter's business, and this loop reads nothing an adapter declares.
    ///
    /// In order: the print already carrying that identifier; otherwise the most
    /// recently opened print with no end recorded, no provider identifier, the
    /// alert's own file name and a job the alert's start may be
    /// ([`listing::may_have_started_it`]), which is a job somebody found before
    /// the provider reported on it and which takes the identifier here;
    /// otherwise a print opened for it. The file name is the one key the two
    /// sides share — the provider names the job by the file the printer
    /// reported, and the printer names it by that same file — and the start is
    /// what tells that job from a later one of the same file.
    ///
    /// Nothing here reads the printer: an alert is written down before anything
    /// is asked of a port, and a print a later job replaced is closed by the
    /// next read that finds that job, not by an alert about it.
    ///
    /// Answers whether this opened it, so that the print's `print_started` is
    /// written once the alert itself has been.
    async fn resolve_print(&self, alert: &NormalizedAlert) -> Result<Resolution, CoreError> {
        let Some(provider_print) = &alert.print else {
            return Ok(Resolution::NoPrint);
        };
        let _resolving = self.resolving().await;
        if let Some(found) = self
            .stores()
            .prints
            .print_by_provider_id(provider_print.id)
            .await?
        {
            return Ok(Resolution::Existing(found));
        }
        if let Some(file_name) = &provider_print.file_name {
            let unattached = self
                .stores()
                .prints
                .open_prints()
                .await?
                .into_iter()
                .find(|open| {
                    open.provider_print_id.is_none()
                        && open.file_name.as_ref() == Some(file_name)
                        && listing::may_have_started_it(open, provider_print.started_at)
                });
            if let Some(found) = unattached {
                let attached = self
                    .stores()
                    .prints
                    .attach_obico_print(found.id, provider_print.id)
                    .await?;
                return Ok(Resolution::Existing(attached));
            }
        }
        let opened = self
            .stores()
            .prints
            .open_print(Some(provider_print.id), provider_print.file_name.clone())
            .await?;
        Ok(Resolution::Opened(opened))
    }

    /// Fetch and store the image an alert names, recording either failure.
    async fn write_image(
        &self,
        print: &PrintRecord,
        event: &EventRecord,
        image_url: Option<String>,
    ) -> Option<(ImageRef, Timestamp)> {
        let source_url = image_url?;
        let fetched = match self.vision().fetch_image(source_url.clone()).await {
            Ok(fetched) => fetched,
            Err(error) => {
                self.record_port_failure(
                    print.id,
                    event.id,
                    PortFailureSite::ImageWrite,
                    error.to_string(),
                )
                .await;
                return None;
            }
        };
        let captured_at = fetched.captured_at.unwrap_or_else(|| self.clock().now());
        match self
            .stores()
            .images
            .put_image(
                print.id,
                event.id,
                Some(source_url),
                fetched.content_type,
                fetched.bytes,
            )
            .await
        {
            Ok(record) => Some((
                ImageRef {
                    id: record.id,
                    sha256: record.sha256,
                },
                captured_at,
            )),
            Err(error) => {
                self.record_port_failure(
                    print.id,
                    event.id,
                    PortFailureSite::ImageWrite,
                    error.to_string(),
                )
                .await;
                None
            }
        }
    }

    /// A frame from the server's own camera as a detector's alert arrives,
    /// stored against the alert: what the alert's check is composed from, as a
    /// scheduled check is composed from the frame it took.
    ///
    /// The detector's picture is not necessarily the camera's stream at the
    /// calibration's resolution — Obico's is 1280x720 of a 1920x1080 stream —
    /// so on a print whose check would be composed, the alert's own frame is
    /// the camera's. Nothing is asked where no check of the print would be.
    async fn alert_camera_frame(
        &self,
        print: &PrintRecord,
        event: &EventRecord,
    ) -> AlertCameraFrame {
        if !self
            .check_images
            .get()
            .is_some_and(|images| images.composes(print.id))
        {
            return AlertCameraFrame::NotAsked;
        }
        match self.stored_camera_frame(print, event.id).await {
            Ok(StoredFrame { image, captured_at }) => AlertCameraFrame::Had { image, captured_at },
            Err(detail) => AlertCameraFrame::Missing(detail),
        }
    }

    /// A frame from the server's own camera, taken now and stored against one
    /// event of the print, or why there is none.
    pub(crate) async fn stored_camera_frame(
        &self,
        print: &PrintRecord,
        event_id: EventId,
    ) -> Result<StoredFrame, String> {
        let (url, image) = match self.fetch_configured_frame(Some(print.id)).await {
            Some((url, Frame::Good(image))) => (url, image),
            Some((_, Frame::Failed(detail))) => return Err(detail),
            Some((_, Frame::Degraded(degraded))) => return Err(degraded.detail),
            None => return Err("no camera is configured".to_owned()),
        };
        let captured_at = image.captured_at.unwrap_or_else(|| self.clock().now());
        match self
            .stores()
            .images
            .put_image(
                print.id,
                event_id,
                Some(url),
                image.content_type,
                image.bytes,
            )
            .await
        {
            Ok(record) => Ok(StoredFrame {
                image: ImageRef {
                    id: record.id,
                    sha256: record.sha256,
                },
                captured_at,
            }),
            Err(error) => {
                let detail = error.to_string();
                self.record_port_failure(
                    print.id,
                    event_id,
                    PortFailureSite::ImageWrite,
                    detail.clone(),
                )
                .await;
                Err(detail)
            }
        }
    }

    /// Collect the context, run one turn on it, and persist what it answered.
    ///
    /// `earlier` is what arrived for the print before `arrival` while an
    /// earlier turn was running and that turn never took, oldest first.
    ///
    /// Answers the terminal state the printer reported, when it reported one,
    /// and runs nothing for a print that ended — at a read that found its job
    /// over — before this turn came to hold it.
    async fn supervise(
        &self,
        print: &PrintRecord,
        arrival: &Arrival,
        earlier: Vec<Arrival>,
    ) -> Result<Supervised, CoreError> {
        let event = &arrival.event;
        let guard = self.turns().acquire(print.id).await;
        let Some(held) = self.stores().prints.print(print.id).await? else {
            return Ok(Supervised::Ended);
        };
        let ended = held.ended_at.is_some();
        if ended && !concerns_its_end(event.kind()) {
            return Ok(Supervised::Ended);
        }
        let mut context = self.gather_context(print, Some(event.id)).await?;
        let printer_state = context
            .printer
            .as_ref()
            .map(|snapshot| snapshot.connection.clone());
        let terminal = printer_state
            .clone()
            .filter(|state| TERMINAL_STATES.contains(state));
        let shown = self.check_image_for(print, arrival, &context).await;
        context.camera_view = shown.camera_view;
        let measured_finding = self.finding_for(print, arrival, &shown).await;
        let (handed, image_path) = (shown.as_recorded(event.id), shown.path);
        let mut agent = context.for_agent(None);
        agent.bounds = self.agent_bounds_of(&context);
        let facts = crate::context::turn_facts(&agent, event.id);
        let situation = TurnSituation {
            measured_finding,
            printer_state,
            detector_warned: arrival.detection.map(|detection| detection.warning),
            detector_paused_the_print: arrival
                .detection
                .map(|detection| detection.paused_the_print),
            arrived_while_busy: earlier
                .iter()
                .map(|left| crate::context::as_a_turn_reads(&left.event))
                .collect(),
            noticed: noticed_of(event),
            frame_captured_at: shown.captured_at,
            image: shown.note,
            image_kind: shown.kind,
            image_fallback: shown.fallback,
        };
        // The turn's credentials are bound to it from here, and revoked the
        // moment it returns — whatever it returned — and when this future is
        // abandoned, because dropping what was opened revokes too.
        let opened = self.open_turn(print.id, image_path.is_some());
        self.forget_acknowledged_by_turn(print.id);
        // A print the printer holds at its own stop is stopped already, though
        // `OctoPrint` may go on saying `Printing`: a `stop` there asks for no
        // pause, which would stop it again once a person continues it.
        let held_by_printer = self.printer_stop_open(print.id);
        let running = situation.printer_state == Some(PrinterState::Printing) && !held_by_printer;
        let access = self.stop_aware(print.id, opened.access(), held_by_printer);
        let turn = self
            .agent()
            .run_turn(
                TurnRequest {
                    print_id: print.id,
                    event: crate::context::as_a_turn_reads(event),
                    image_path,
                    context_command: self.config().context_command_for(print.id),
                    facts,
                    situation,
                },
                access,
            )
            .await;
        opened.revoke();
        let acknowledged_by_command = self.forget_acknowledged_by_turn(print.id);
        let asked_to_stop = self.forget_stop_asked(print.id);
        self.forget_stop_carried_out(print.id);
        drop(guard);
        match turn {
            Ok(outcome) => {
                // An answer of `stop` on a print that was running, from a turn
                // that asked for no pause or cancel, stopped nothing.
                let stop_unacted = (running
                    && !asked_to_stop
                    && outcome.assessment.disposition == Disposition::Stop)
                    .then(|| {
                        (
                            outcome.session.session_name.clone(),
                            outcome.assessment.summary.clone(),
                        )
                    });
                self.record_answered(print.id, event.id, outcome, handed, acknowledged_by_command)
                    .await?;
                if let Some(said) = stop_unacted {
                    self.record_unacted_stop(print.id, event.id, said).await?;
                }
            }
            Err(error) => {
                self.record_port_failure(
                    print.id,
                    event.id,
                    PortFailureSite::SupervisionTurn,
                    error.to_string(),
                )
                .await;
            }
        }
        // A print already over has nothing a terminal state could close: its
        // turn on its end ran, and what was handed to it meanwhile is next.
        Ok(match terminal {
            Some(state) if !ended => Supervised::Terminal(state),
            _ => Supervised::Ran,
        })
    }

    /// What the server measured on a check's frame that its turn is handed.
    ///
    /// At the printer's own stop the firmware has parked the head and lowered
    /// the bed off the plan's height, while `OctoPrint` may go on saying
    /// `Printing`: a frame then measures the part off its walls where nothing
    /// moved, and nothing the stop holds is a pause to ask for
    /// ([`crate::printer_stop`]). So no measured finding is handed. A part
    /// measured as moved is held to a second frame first.
    async fn finding_for(
        &self,
        print: &PrintRecord,
        arrival: &Arrival,
        shown: &CheckShown,
    ) -> Option<printobserver_supervisor_api::MeasuredFinding> {
        if self.printer_stop_open(print.id) {
            return None;
        }
        let against = match &shown.measured {
            Measured::Nothing => return None,
            Measured::Found(finding) => return Some(finding.clone()),
            Measured::Moved(against) => against,
        };
        let event = &arrival.event;
        let first_at = shown
            .captured_at
            .unwrap_or_else(|| captured_at_of(event, arrival.frame_captured_at));
        self.settled_finding(print, event.id, first_at, shown.plan.as_ref(), against)
            .await
            .filter(|_| !self.printer_stop_open(print.id))
    }

    /// Write down what an answered turn said — the session it opened, its
    /// assessment, the image it was handed — and acknowledge its event from
    /// the answer when the turn acknowledged nothing by command.
    async fn record_answered(
        &self,
        print_id: PrintId,
        event_id: EventId,
        outcome: printobserver_supervisor_api::TurnOutcome,
        check_image: Option<TurnCheckImage>,
        acknowledged_by_command: bool,
    ) -> Result<(), CoreError> {
        if outcome.phase == SessionPhase::Created {
            self.append_system_event(
                print_id,
                EventBody::of(&SupervisionSessionOpenedPayload {
                    session_name: outcome.session.session_name.clone(),
                    harness_identity: outcome.session.harness_identity.clone(),
                })?,
            )
            .await?;
        }
        let session_name = outcome.session.session_name.clone();
        self.stores().sessions.put_session(outcome.session).await?;
        let assessment = outcome.assessment;
        self.append_system_event(
            print_id,
            EventBody::of(&AgentAssessmentPayload {
                session_name: session_name.clone(),
                assessment: assessment.clone(),
                check_image,
            })?,
        )
        .await?;
        if !acknowledged_by_command
            && let Err(error) = self
                .acknowledge_from_answer(print_id, event_id, session_name, &assessment)
                .await
        {
            // The turn answered; an acknowledgement that could not be
            // made is recorded against its event and ends nothing. Only a
            // store failing mid-turn reaches here, which the real store can
            // be made to do only by breaking its database under a running
            // server; the core journey
            // `an_acknowledgement_the_answer_cannot_make_is_recorded_and_supervision_goes_on`
            // proves it over a store that fails its history read instead.
            self.record_port_failure(
                print_id,
                event_id,
                PortFailureSite::SupervisionTurn,
                format!("the answer's acknowledgement could not be made: {error}"),
            )
            .await;
        }
        Ok(())
    }

    /// Write down that the agent answered a running print should stop and
    /// stopped nothing, when the print is still open: its history is where a
    /// refused pause is, which is what the person reading it reads.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when the print or its history could not
    /// be read or written.
    async fn record_unacted_stop(
        &self,
        print_id: PrintId,
        event_id: EventId,
        (session_name, summary): (String, String),
    ) -> Result<(), CoreError> {
        let open = self
            .stores()
            .prints
            .print(print_id)
            .await?
            .is_some_and(|print| print.ended_at.is_none());
        if !open {
            return Ok(());
        }
        self.append_system_event(
            print_id,
            EventBody::of(&AgentStopUnactedPayload {
                event_id,
                session_name,
                summary,
            })?,
        )
        .await?;
        Ok(())
    }

    /// The image a check of one arrival is shown, the line saying what it is,
    /// which image it is and why, and when the frame it shows was captured,
    /// made where the job stood in the print's own file, as `context` read the
    /// printer, its job and its bed: none when the arrival carries no frame.
    ///
    /// A detector's alert whose camera frame was had is shown that frame's
    /// three-panel image; where it was not had or not composed, the detector's
    /// own picture, as any check is shown its frame. Only the camera's own
    /// frames are judged against its calibration: a detector's picture is not
    /// necessarily its stream at its size.
    ///
    /// After a planned colour change the line ends saying what is printed
    /// since it, the colour planned, and whether colour is judged on this
    /// check ([`colour_clause`](crate::check_image::colour_clause)): the
    /// server knows which image it is and the change it carries on from, so
    /// the agent is never left to pick the rule.
    async fn check_image_for(
        &self,
        print: &PrintRecord,
        arrival: &Arrival,
        context: &PrintContext,
    ) -> CheckShown {
        let job = context.job.as_ref();
        let paused = context
            .printer
            .as_ref()
            .is_some_and(|snapshot| snapshot.connection == PrinterState::Paused);
        let bed = (paused, context.bed.as_ref().and_then(|bed| bed.lowered_mm));
        let plan = self.plan_position(print, job).await;
        let mut shown = self
            .check_image_at(print, arrival, job, plan.clone(), bed)
            .await;
        let at_change = arrival
            .event
            .body
            .is::<crate::kinds::FilamentChangePlannedResumedPayload>();
        let captured_at = shown
            .captured_at
            .unwrap_or_else(|| captured_at_of(&arrival.event, arrival.frame_captured_at));
        let previous = self.note_check_captured(print.id, shown.kind, captured_at);
        if let (Some(kind), Some(plan)) = (shown.kind, plan.as_ref()) {
            let mut said = shown.note.take().unwrap_or_default();
            if let Some(clause) = crate::check_image::colour_clause(plan, kind, at_change) {
                said.push_str(&clause);
            }
            if let Some(clause) = self
                .change_waste_clause(
                    print.id,
                    plan,
                    kind,
                    match kind {
                        printobserver_supervisor_api::ImageKind::ThreePanel => {
                            shown.earlier_captured_at
                        }
                        printobserver_supervisor_api::ImageKind::WholeFrame => previous,
                    },
                    at_change,
                )
                .await
            {
                said.push_str(clause);
            }
            shown.note = (!said.is_empty()).then_some(said);
        }
        self.tell_fallback_once(print.id, &mut shown);
        shown.plan = plan;
        shown
    }

    /// Keep when the frame a check of a print was shown was captured, and
    /// answer when the print's check before it was: what a whole frame, which
    /// shows no panel 3, is compared with.
    fn note_check_captured(
        &self,
        print_id: PrintId,
        kind: Option<printobserver_supervisor_api::ImageKind>,
        at: Timestamp,
    ) -> Option<Timestamp> {
        let mut captured = self
            .last_check_captured_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if kind.is_some() {
            captured.insert(print_id, at)
        } else {
            captured.get(&print_id).copied()
        }
    }

    /// Hand a print's turns each whole-frame reason once: the first check
    /// given a reason's code keeps its code and message, and every later
    /// check given that code again is told neither, its line saying the
    /// reason was told already ([`TOLD_FALLBACK`](crate::check_image::TOLD_FALLBACK)).
    /// The server keeps that account rather than leaving a turn to remember
    /// what an earlier one told the person.
    ///
    /// A lowered bed is told at every check it is given to: it is a passing
    /// state, its depth may differ from one stop to the next, and the frame
    /// is read under it. Told once, a later stop's check was left without
    /// it, and the agent, replayed, read hairs on a frame taken 50 mm below
    /// the plan as grown since frames taken at it and paused the print.
    fn tell_fallback_once(&self, print_id: PrintId, shown: &mut CheckShown) {
        let Some(fallback) = shown.fallback.as_ref() else {
            return;
        };
        if fallback.code == printobserver_supervisor_api::WholeFrameReasonCode::BedLowered {
            return;
        }
        let mut told = self
            .told_fallbacks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let codes = told.entry(print_id).or_default();
        if !codes.contains(&fallback.code) {
            codes.push(fallback.code);
            return;
        }
        let message = fallback.message.clone();
        shown.note = shown
            .note
            .take()
            .map(|note| note.replacen(&message, crate::check_image::TOLD_FALLBACK, 1));
        shown.fallback = None;
    }

    /// The image a check of one arrival is shown, made where the job stood
    /// at `plan`, as [`check_image_for`](Self::check_image_for) answers it but
    /// for what it says of colour.
    async fn check_image_at(
        &self,
        print: &PrintRecord,
        arrival: &Arrival,
        job: Option<&JobSnapshot>,
        plan: Option<crate::check_image::PlanPosition>,
        (paused, bed_lowered_mm): (bool, Option<f64>),
    ) -> CheckShown {
        let event = &arrival.event;
        let imageless = CheckShown {
            captured_at: arrival.frame_captured_at,
            ..CheckShown::default()
        };
        let Some(reference) = &event.image else {
            return imageless;
        };
        // What the camera's own frame says of the camera stands for the check
        // when the detector's picture is shown instead, which no landmark of
        // the camera's calibration is judged on.
        let mut camera_frame_view = None;
        if let AlertCameraFrame::Had { image, captured_at } = &arrival.camera_frame {
            let shown = self
                .shown_image_of(
                    image,
                    Some(print.id),
                    *captured_at,
                    ImageUse::Check,
                    plan.clone(),
                    true,
                    paused,
                    bed_lowered_mm,
                )
                .await;
            camera_frame_view = shown.as_ref().and_then(|shown| shown.camera_view);
            if let Some(shown) = shown.filter(|shown| shown.composite) {
                self.note_check_frame(print, job, *captured_at);
                let kind = Some(shown.kind());
                let note = shown
                    .note
                    .map(|note| format!("{note}; {ALERT_CAMERA_FRAME_NOTE}"));
                return CheckShown {
                    kind,
                    path: Some(shown.path),
                    note,
                    fallback: shown.fallback,
                    earlier_captured_at: shown.earlier_captured_at,
                    captured_at: Some(*captured_at),
                    measured: shown.measured,
                    plan: None,
                    camera_view: shown.camera_view,
                };
            }
        }
        let captured_at = captured_at_of(event, arrival.frame_captured_at);
        self.note_check_frame(print, job, captured_at);
        let missing = match &arrival.camera_frame {
            AlertCameraFrame::Missing(why) => Some(why.as_str()),
            AlertCameraFrame::NotAsked | AlertCameraFrame::Had { .. } => None,
        };
        self.shown_image_of(
            reference,
            Some(print.id),
            captured_at,
            ImageUse::Check,
            plan,
            arrival.detection.is_none(),
            paused,
            bed_lowered_mm,
        )
        .await
        .map_or(imageless, |shown| {
            let kind = Some(shown.kind());
            let note = match (shown.note, missing) {
                (Some(note), Some(why)) => Some(format!(
                    "{note}; the detector's own picture, because the camera gave no frame of its own as the alert arrived: {why}"
                )),
                (note, _) => note,
            };
            CheckShown {
                path: Some(shown.path),
                note,
                kind,
                fallback: shown.fallback,
                earlier_captured_at: shown.earlier_captured_at,
                captured_at: arrival.frame_captured_at,
                measured: shown.measured,
                plan: None,
                camera_view: shown.camera_view.or(camera_frame_view),
            }
        })
    }

    /// Note the frame a check was shown, so the plan's rise can later be
    /// measured from it, as from a look's.
    ///
    /// A check's frame — an alert's as much as an observation's — is one the
    /// agent was shown. Measured only from observations and looks, a check
    /// after an alert, a pause and a person's resume was told the rise since
    /// the print's first frame hours before, and paused a print growing as
    /// planned for not having risen that far (`warning-after-resume`).
    fn note_check_frame(
        &self,
        print: &PrintRecord,
        job: Option<&JobSnapshot>,
        captured_at: Timestamp,
    ) {
        if let Some(job) = job
            && print.ended_at.is_none()
            && job.file_name.is_some()
            && job.file_name == print.file_name
            && let Some(position) = job.file_position_bytes
        {
            self.gcode_indexes()
                .note_look(print.id, captured_at, position, self.clock().now());
        }
    }

    /// Note that the running turn on one print asked to pause or cancel it,
    /// whatever policy makes of the request: what an answer of `stop` is held
    /// to.
    pub(crate) fn note_stop_asked(&self, print_id: PrintId, action: &PrintAction) {
        if action.actor().class() == crate::records::ActorClass::Agent
            && matches!(
                action,
                PrintAction::Pause { .. } | PrintAction::Cancel { .. }
            )
        {
            self.stopped_by_turn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(print_id);
        }
    }

    /// A turn's issuer that also says whether the turn asked to stop its print
    /// and whether a pause or cancel was carried out, each forgotten first so
    /// the turn starts with neither, and whether the printer held the print at
    /// its own stop when the turn began.
    fn stop_aware(
        &self,
        print_id: PrintId,
        inner: std::sync::Arc<dyn printobserver_supervisor_api::TurnAccess>,
        held_by_printer: bool,
    ) -> std::sync::Arc<StopAware> {
        self.forget_stop_asked(print_id);
        self.forget_stop_carried_out(print_id);
        std::sync::Arc::new(StopAware {
            inner,
            print_id,
            stops: std::sync::Arc::clone(&self.stopped_by_turn),
            carried_out: std::sync::Arc::clone(&self.stop_carried_out_by_turn),
            held_by_printer,
        })
    }

    /// Note that a pause or cancel the agent asked for on one print was carried
    /// out: taken by policy and done by the printer.
    pub(crate) fn note_stop_carried_out(&self, print_id: PrintId, action: &PrintAction) {
        if action.actor().class() == crate::records::ActorClass::Agent
            && matches!(
                action,
                PrintAction::Pause { .. } | PrintAction::Cancel { .. }
            )
        {
            self.stop_carried_out_by_turn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(print_id);
        }
    }

    /// Forget whether a turn on one print had a pause or cancel carried out.
    fn forget_stop_carried_out(&self, print_id: PrintId) {
        self.stop_carried_out_by_turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&print_id);
    }

    /// Forget whether a turn on one print asked to stop it, answering whether
    /// one had.
    fn forget_stop_asked(&self, print_id: PrintId) -> bool {
        self.stopped_by_turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&print_id)
    }

    /// Note that the running turn on one print acknowledged its event by
    /// command.
    pub(crate) fn note_acknowledged_by_turn(&self, print_id: PrintId) {
        self.acknowledged_by_turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(print_id);
    }

    /// Forget whether a turn on one print acknowledged by command, answering
    /// whether one had.
    fn forget_acknowledged_by_turn(&self, print_id: PrintId) -> bool {
        self.acknowledged_by_turn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&print_id)
    }

    /// Acknowledge the event a turn was about from the turn's answer, as the
    /// agent in the session it answered in: the same request, through the same
    /// policy, as the agent's own command would have made.
    ///
    /// A print that has ended by the time the turn answers is not
    /// acknowledged: its record is closed, and nothing is left to carry on or
    /// stop.
    ///
    /// # Errors
    ///
    /// Returns the store's own error when the request could not be recorded. A
    /// refusal by policy is recorded with the request and is not an error.
    async fn acknowledge_from_answer(
        &self,
        print_id: PrintId,
        event_id: EventId,
        session_name: String,
        assessment: &AgentAssessment,
    ) -> Result<(), CoreError> {
        let open = self
            .stores()
            .prints
            .print(print_id)
            .await?
            .is_some_and(|print| print.ended_at.is_none());
        if !open {
            return Ok(());
        }
        let disposition = match assessment.disposition {
            Disposition::Continue => AcknowledgementDisposition::Continue,
            Disposition::Watch => AcknowledgementDisposition::Watch,
            Disposition::Stop => AcknowledgementDisposition::Stop,
        };
        self.request_action(
            print_id,
            PrintAction::AcknowledgeFailure {
                event_id,
                disposition,
                reason: assessment.why.clone(),
                actor: Actor::Agent { session_name },
            },
        )
        .await?;
        Ok(())
    }

    /// Gather the current context of one print, including while its
    /// supervision turn is running.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::NoSuchPrint`] when nothing is held under that
    /// identifier, and the store's own error when the context could not be
    /// read.
    pub async fn context(&self, print_id: PrintId) -> Result<PrintContext, CoreError> {
        let print = self
            .stores()
            .prints
            .print(print_id)
            .await?
            .ok_or(CoreError::NoSuchPrint { print_id })?;
        self.gather_context(&print, None).await
    }

    /// What a supervision turn reads of one print's context, carrying only the
    /// events newer than `since` when it names one.
    ///
    /// Every event newer than the one named is carried, however many the
    /// recent window would hold: the window is widened to the history's
    /// largest page when the event is older than it.
    ///
    /// # Errors
    ///
    /// Answers [`CoreError::NoSuchPrint`] and the store's own error as
    /// [`Self::context`] does, and [`StoreError::NotFound`] when `since` names
    /// none of the print's latest [`MAX_HISTORY_LIMIT`] events.
    ///
    /// [`StoreError::NotFound`]: crate::store::StoreError::NotFound
    /// [`MAX_HISTORY_LIMIT`]: crate::store::MAX_HISTORY_LIMIT
    pub async fn agent_context(
        &self,
        print_id: PrintId,
        since: Option<printobserver_types::EventId>,
    ) -> Result<AgentContext, CoreError> {
        self.context_since(print_id, since)
            .await
            .map(|(_, agent)| agent)
    }

    /// What the agent itself reads of one print's context: [`Self::agent_context`]
    /// with its bounds held to the agent's own correction limits, at the file's
    /// nozzle target where the print is ([`crate::nozzle_follow`]), so that it
    /// sees the range it may ask for before it asks.
    ///
    /// # Errors
    ///
    /// As [`Self::agent_context`].
    pub async fn agents_own_context(
        &self,
        print_id: PrintId,
        since: Option<printobserver_types::EventId>,
    ) -> Result<AgentContext, CoreError> {
        let (context, mut agent) = self.context_since(print_id, since).await?;
        agent.bounds = self.agent_bounds_of(&context);
        Ok(agent)
    }

    /// One print's whole context, and what a turn reads of it since an event.
    async fn context_since(
        &self,
        print_id: PrintId,
        since: Option<printobserver_types::EventId>,
    ) -> Result<(PrintContext, AgentContext), CoreError> {
        let context = self.context(print_id).await?;
        let Some(event) = since else {
            let agent = context.for_agent(None);
            return Ok((context, agent));
        };
        let wider;
        let newer = if let Some(newer) = newer_than(&context.recent_events, event) {
            newer
        } else {
            wider = self
                .recent_events_of(&context.print, crate::store::MAX_HISTORY_LIMIT)
                .await?;
            newer_than(&wider, event).ok_or_else(|| {
                CoreError::Store(crate::store::StoreError::NotFound {
                    what: format!(
                        "event {event} among print {print_id}'s latest {} events",
                        crate::store::MAX_HISTORY_LIMIT
                    ),
                })
            })?
        };
        let agent = context.for_agent(Some(Since { event, newer }));
        Ok((context, agent))
    }

    /// Read one print's whole context, recording a printer read that fails.
    ///
    /// A read failure is recorded against the event being handled when there is
    /// one; a context read that no event prompted has nowhere to record it and
    /// carries the absence in the context itself, which is what an absent
    /// `printer` or `job` means.
    ///
    /// The job read settles the open prints exactly as the listing's does
    /// ([`crate::listing`]) before the rest of the context is read: a job found
    /// over closes the print, a later job of its file closes it as replaced,
    /// and a job found to be its own is recorded on it — so the context
    /// answered is the print as it now stands. Within a turn the turn holds the
    /// print, and that turn closes it.
    async fn gather_context(
        &self,
        print: &PrintRecord,
        event_id: Option<printobserver_types::EventId>,
    ) -> Result<PrintContext, CoreError> {
        let printer = match self.read_snapshot().await {
            Ok(snapshot) => Some(snapshot),
            Err(error) => {
                self.record_read_failure(
                    print.id,
                    event_id,
                    PortFailureSite::PrinterSnapshot,
                    error.to_string(),
                )
                .await;
                None
            }
        };
        // The job is read and settled under one hold on resolution, as the
        // listing's is. A start holds it from the read that chooses its print
        // until the printer has been asked to start, so a job read before that
        // hold and settled after it would be the idle machine the start has
        // since moved, and would close the print the start had just opened.
        let resolving = self.resolving().await;
        let job = match self.read_job().await {
            Ok(job) => Some(job),
            Err(error) => {
                self.record_read_failure(
                    print.id,
                    event_id,
                    PortFailureSite::PrinterJob,
                    error.to_string(),
                )
                .await;
                None
            }
        };
        let print = match &job {
            Some(job) if print.ended_at.is_none() => self.settle_for_context(print, job).await?,
            _ => print.clone(),
        };
        drop(resolving);
        let print = &print;
        let manifest = self.stores().prints.manifest(print.id).await?;
        let bounds = self.bounds_for(Some(print), print.id).await?;
        let interventions = self.stores().actions.active_interventions(print.id).await?;
        let recent_events = self
            .recent_events_of(print, self.config().recent_events)
            .await?;
        let latest_image = recent_events.iter().find_map(|record| record.image.clone());
        let slicer = self
            .slicer_plan(print, job.as_ref(), &interventions)
            .await?;
        let printer_stop = self.printer_stop(print.id, printer.as_ref(), job.as_ref());
        let held_settings = self
            .held_settings(print, printer.as_ref(), slicer.as_ref())
            .await?;
        let (chamber, heatbreak, heat_warnings) = self.chamber_facts(print.id);
        let last_resume = self.last_resume(print, job.as_ref());
        let bed = self.bed_facts(slicer.as_ref().and_then(|plan| plan.z_mm));
        Ok(PrintContext {
            print: print.clone(),
            printer,
            job,
            manifest,
            bounds: bounds.effective,
            interventions,
            recent_events,
            latest_image,
            detector: self.detector_health_for(print.id),
            slicer,
            printer_stop,
            chamber,
            heatbreak,
            heat_warnings,
            last_resume,
            bed,
            held_settings,
            printer_fans: self.printer_fans(),
            camera_view: None,
        })
    }

    /// One print's most recent events, newest first: its own, and what the
    /// printer watch recorded of the machine since it opened, which is the
    /// printer's and carries no print.
    async fn recent_events_of(
        &self,
        print: &PrintRecord,
        limit: u32,
    ) -> Result<Vec<EventRecord>, CoreError> {
        let mut events = self
            .stores()
            .events
            .history(HistoryQuery {
                print_id: print.id,
                kinds: Vec::new(),
                since: None,
                until: None,
                limit: Some(limit),
            })
            .await?;
        let kinds = crate::watch::PRINTER_WATCH_KINDS
            .iter()
            .filter_map(|kind| printobserver_types::EventKind::new(*kind).ok())
            .collect();
        let watched = self
            .stores()
            .timeline
            .timeline(crate::store::TimelineQuery {
                kinds,
                since: Some(print.opened_at),
                until: None,
                spool_id: None,
                before: None,
                limit: Some(limit),
            })
            .await?;
        events.extend(watched.into_iter().filter(|event| event.print_id.is_none()));
        events.sort_by_key(|event| core::cmp::Reverse((event.received_at, event.id)));
        events.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        Ok(events)
    }

    /// Where one image's bytes are, when the store still has them.
    pub(crate) async fn image_path(&self, image: &ImageRef) -> Option<std::path::PathBuf> {
        match self.stores().images.image(image.id).await {
            Ok(ImageLookup::Found { path, .. }) => Some(path),
            _ => None,
        }
    }

    /// Settle the open prints against the job a context read found, and
    /// answer the print the context is about as that left it.
    ///
    /// The caller holds resolution from before it read that job.
    async fn settle_for_context(
        &self,
        print: &PrintRecord,
        job: &JobSnapshot,
    ) -> Result<PrintRecord, CoreError> {
        let observed = ObservedJob {
            job: job.clone(),
            observed_at: self.clock().now(),
        };
        let settled = self.settle_open_prints(&observed).await?;
        match settled.running {
            Some(running) if running.id == print.id => Ok(running),
            _ if settled.closed.contains(&print.id) => Ok(self
                .stores()
                .prints
                .print(print.id)
                .await?
                .unwrap_or_else(|| print.clone())),
            _ => Ok(print.clone()),
        }
    }

    /// End the print, expire what it had running, and close its session.
    ///
    /// The interventions are expired **before** the print is ended, because a
    /// restoration is an action against the print and a print that has already
    /// ended is one no action may be taken against.
    ///
    /// The caller holds the print's turn, so no turn is acting on it while it
    /// closes. Answers whether this closed it: a print already ended — by
    /// another read, or by the turn that held it — is left as it ended.
    ///
    /// The print's filament is settled after its interventions are expired
    /// and before it is ended ([`crate::accounting`]): a crash between the two
    /// leaves a settled, open print, which the next close-out only ends.
    /// `closing_job` is the job read that found the print over, when there
    /// was one; without it the settlement reads the job itself.
    pub(crate) async fn close_out_print(
        &self,
        print_id: PrintId,
        state: &PrinterState,
        reason: &str,
        closing_job: Option<&JobSnapshot>,
    ) -> Result<bool, CoreError> {
        let print = match self.stores().prints.print(print_id).await? {
            Some(print) if print.ended_at.is_none() => print,
            _ => return Ok(false),
        };
        self.forget_detector_pause(print_id);
        self.record_outside_pause(print_id, true).await?;
        self.expire_all_active(print_id).await?;
        self.settle_filament(&print, state, reason, closing_job)
            .await?;
        self.stores()
            .prints
            .end_print(
                print_id,
                state.clone(),
                self.clock().now(),
                reason.to_owned(),
            )
            .await?;
        self.close_session_of(print_id, reason).await?;
        self.drop_gcode_spool(print_id);
        self.forget_planned_changes(print_id);
        let stop_closed = self.close_printer_stop(print_id).await;
        self.follow_up_end(print_id).await;
        stop_closed?;
        Ok(true)
    }

    /// Append one event this system raised itself.
    pub(crate) async fn append_system_event(
        &self,
        print_id: PrintId,
        body: EventBody,
    ) -> Result<EventRecord, CoreError> {
        self.append_system_event_to(Some(print_id), body).await
    }

    /// Append one event the supervisor itself raised, to a print's history or
    /// to the printer's when it names none.
    pub(crate) async fn append_system_event_to(
        &self,
        print_id: Option<PrintId>,
        body: EventBody,
    ) -> Result<EventRecord, CoreError> {
        Ok(self
            .stores()
            .events
            .append_event(EventDraft {
                print_id,
                source: system_source(),
                received_at: self.clock().now(),
                body,
                raw: None,
            })
            .await?)
    }

    /// Record a printer read that failed, when an event prompted the read.
    async fn record_read_failure(
        &self,
        print_id: PrintId,
        event_id: Option<printobserver_types::EventId>,
        site: PortFailureSite,
        detail: String,
    ) {
        if let Some(event_id) = event_id {
            self.record_port_failure(print_id, event_id, site, detail)
                .await;
        }
    }

    /// Record that a port failed while one event was being handled.
    ///
    /// The event is already in the history by the time any of these sites is
    /// reached, which is what gives the failure somewhere to be recorded.
    /// Nothing is answered to the caller: the loop survives this and goes on.
    pub(crate) async fn record_port_failure(
        &self,
        print_id: PrintId,
        event_id: printobserver_types::EventId,
        site: PortFailureSite,
        detail: String,
    ) {
        self.record_port_failure_to(Some(print_id), event_id, site, detail)
            .await;
    }

    /// Record that a port failed while one event was being handled, in the
    /// history that event is in: a print's, or the printer's when it names
    /// none.
    pub(crate) async fn record_port_failure_to(
        &self,
        print_id: Option<PrintId>,
        event_id: printobserver_types::EventId,
        site: PortFailureSite,
        detail: String,
    ) {
        // A record that will not render is dropped exactly as one the store
        // refuses is: the failure it was about has already been answered, and
        // the loop survives not having written it down.
        let Ok(body) = EventBody::of(&PortFailurePayload {
            event_id,
            site,
            detail,
        }) else {
            return;
        };
        let _ = self.append_system_event_to(print_id, body).await;
    }
}

/// One turn's access as its port is handed it, saying too whether the turn
/// has asked for its print to be paused or cancelled.
struct StopAware {
    /// The turn's own issuer.
    inner: std::sync::Arc<dyn printobserver_supervisor_api::TurnAccess>,
    /// The print the turn is about.
    print_id: PrintId,
    /// The prints whose running turn has asked to stop them.
    stops: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<PrintId>>>,
    /// The prints whose running turn has had a pause or cancel carried out.
    carried_out: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<PrintId>>>,
    /// Whether the printer held the print at its own stop when the turn began.
    held_by_printer: bool,
}

impl printobserver_supervisor_api::TurnAccess for StopAware {
    fn issue(
        &self,
        session: &printobserver_supervisor_api::TurnSession,
    ) -> Result<printobserver_supervisor_api::TurnPass, printobserver_supervisor_api::SupervisorError>
    {
        self.inner.issue(session)
    }

    fn asked_to_stop(&self) -> bool {
        self.stops
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&self.print_id)
    }

    fn stop_carried_out(&self) -> bool {
        self.carried_out
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&self.print_id)
    }

    fn printer_holds_the_print(&self) -> bool {
        self.held_by_printer
    }
}

/// A frame of the server's own camera, stored against one event.
pub(crate) struct StoredFrame {
    /// The stored frame.
    pub(crate) image: ImageRef,
    /// When it was captured.
    pub(crate) captured_at: Timestamp,
}

/// What a check of one arrival was shown: the image, the line saying what it
/// is, which image it is and why, and when its frame was captured.
#[derive(Debug, Clone, Default)]
struct CheckShown {
    /// The image's path.
    path: Option<std::path::PathBuf>,
    /// The line saying what it is.
    note: Option<String>,
    /// Which image it is.
    kind: Option<printobserver_supervisor_api::ImageKind>,
    /// Why it is the whole frame.
    fallback: Option<printobserver_supervisor_api::ImageFallback>,
    /// When the earlier check's frame panel 3 shows was captured.
    earlier_captured_at: Option<Timestamp>,
    /// When the frame it shows was captured, when the turn is told.
    captured_at: Option<Timestamp>,
    /// What the server measured on that frame.
    measured: Measured,
    /// Where the print stood in its plan as the check was made.
    plan: Option<crate::check_image::PlanPosition>,
    /// What the frame's landmarks say of the camera, when they were judged.
    camera_view: Option<crate::bed::CameraView>,
}

impl CheckShown {
    /// What a turn shown this as its check of `event_id` is recorded as
    /// having been handed, with its answer, so the operator can open the very
    /// image each turn judged: nothing when it was handed no image.
    fn as_recorded(&self, event_id: EventId) -> Option<TurnCheckImage> {
        self.path.clone().map(|path| TurnCheckImage {
            event_id,
            path,
            note: self.note.clone(),
            kind: self.kind,
            fallback: self.fallback.clone(),
            frame_captured_at: self.captured_at,
        })
    }
}
