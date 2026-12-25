//! The one more frame a check takes before it says a part has moved.
//!
//! A single frame measured a healthy black part, standing in the lamp's
//! shadow, as gone, and its print was paused. So when a check's frame is
//! measured as showing the part moved ([`MovedAgainst`]), the supervisor
//! waits for the head to move on, takes one more frame, and has it measured
//! against the same earlier frame the first was — never against the first,
//! which after a real move no longer shows the part — before the agent's turn
//! is handed anything.
//!
//! The head has moved on once the job has sent [`MovedAgainst::moves_on`]
//! moves more than it had at the first frame: every place the head could have
//! stood in that frame is then out of the printer's queue. A job that sends no
//! more in [`AT_MOST`], a print that stops, a bed that is lowered, and a camera
//! that gives no newer frame each leave the measurement unconfirmed, which the
//! turn is told in so many words.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use printobserver_supervisor_api::MeasuredFinding;
use printobserver_types::{EventId, PrinterState, Timestamp};

use crate::check_image::{MovedAgainst, PlanPosition};
use crate::events::StoredFrame;
use crate::records::PrintRecord;
use crate::supervisor::Supervisor;

/// How often the job is read while the head moves on.
const POLL: Duration = Duration::from_secs(1);

/// The longest the head is waited on to move on.
pub const AT_MOST: Duration = Duration::from_secs(30);

/// The second frame a doubted check took, and where the print stood in its
/// plan as it did.
#[derive(Debug, Clone)]
pub struct SecondFrame {
    /// Where the stored frame is.
    pub frame: PathBuf,
    /// The stored frame's SHA-256.
    pub frame_sha256: String,
    /// When it was captured.
    pub captured_at: Timestamp,
    /// Where the print stood in its plan.
    pub plan: PlanPosition,
}

/// Whether the job has sent at least `moves` moves since it stood at `from`,
/// by its plan. A job past `from`'s layer is counted from its own layer's
/// start alone.
fn moved_on(from: &PlanPosition, now: &PlanPosition, moves: usize) -> bool {
    let sent = |at: &PlanPosition| {
        at.index
            .planned_heads_before(at.file_position_bytes, usize::MAX)
            .ok()
            .flatten()
            .map(|heads| heads.trail.len())
    };
    let layer = |at: &PlanPosition| at.index.layer_at(at.file_position_bytes);
    let Some(sent_now) = sent(now) else {
        return false;
    };
    let before = if layer(from) == layer(now) {
        sent(from).unwrap_or(sent_now)
    } else {
        0
    };
    now.file_position_bytes > from.file_position_bytes && sent_now.saturating_sub(before) >= moves
}

impl Supervisor {
    /// Take one more frame of a print whose check measured its part as moved,
    /// have it measured against the same earlier frame, and answer what the
    /// turn is handed.
    pub(crate) async fn settled_finding(
        &self,
        print: &PrintRecord,
        event_id: EventId,
        first_at: Timestamp,
        from: Option<&PlanPosition>,
        against: &MovedAgainst,
    ) -> Option<MeasuredFinding> {
        let images = self.check_images.get()?;
        let second = match from {
            Some(from) => {
                self.second_frame(print, event_id, first_at, from, against)
                    .await
            }
            // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
            None => Err("where the print stood in its plan is unknown".to_owned()),
        };
        let settled =
            images.settle_moved(print.id, against, second.as_ref().map_err(String::as_str));
        self.write_judged(print.id, settled.records).await;
        settled.finding
    }

    /// One more frame of the print, taken once the head has moved on from
    /// where `from` left it, or why there is none.
    async fn second_frame(
        &self,
        print: &PrintRecord,
        event_id: EventId,
        first_at: Timestamp,
        from: &PlanPosition,
        against: &MovedAgainst,
    ) -> Result<SecondFrame, String> {
        self.wait_for_the_head(print, from, against.moves_on)
            .await?;
        let StoredFrame { image, captured_at } = self.stored_camera_frame(print, event_id).await?;
        if captured_at <= first_at {
            return Err("the camera gave no newer frame".to_owned());
        }
        let frame = self
            .image_path(&image)
            .await
            // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
            .ok_or("the second frame could not be read back")?;
        // Read after the frame, as a check's own position is, so that a print
        // stopped as it was taken is not measured on a bed off its height.
        // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
        let plan = self.printing_at(print).await?.ok_or(NOT_PLACED)?;
        Ok(SecondFrame {
            frame,
            frame_sha256: image.sha256,
            captured_at,
            plan,
        })
    }

    /// Wait until the job has sent `moves` moves past `from`, for at most
    /// [`AT_MOST`].
    async fn wait_for_the_head(
        &self,
        print: &PrintRecord,
        from: &PlanPosition,
        moves: usize,
    ) -> Result<(), String> {
        // A wait for a real printer to move, so it is measured on the host's
        // own clock; what a replay's clock was moved by counts beside it.
        let started = Instant::now();
        let mut passed = Duration::ZERO;
        loop {
            if let Some(now) = self.printing_at(print).await?
                && moved_on(from, &now, moves)
            {
                return Ok(());
            }
            if started.elapsed().max(passed) >= AT_MOST {
                return Err(format!(
                    "the head had not moved on after {} s",
                    AT_MOST.as_secs()
                ));
            }
            if !Timestamp::pass_replay_time(POLL) {
                crate::delay::Delay::new(POLL)
                    .await
                    .map_err(|error| format!("the wait could not be taken: {error}"))?;
            }
            passed += POLL;
        }
    }

    /// Where the print stands in its plan, read now; none when this read did
    /// not say. An error, saying why, once the print is stopped or its bed is
    /// off the plan's height, when no frame of it can be measured.
    async fn printing_at(&self, print: &PrintRecord) -> Result<Option<PlanPosition>, String> {
        if let Ok(snapshot) = self.read_snapshot().await
            && snapshot.connection != PrinterState::Printing
        {
            return Err("the print stopped printing".to_owned());
        }
        if self.printer_stop_open(print.id) {
            return Err("the printer stopped the print itself".to_owned());
        }
        let job = self.read_job().await.ok();
        let plan = self.plan_position(print, job.as_ref()).await;
        if self.bed_lowered_at(plan.as_ref()).is_some() {
            return Err("the bed is lowered off the plan's height".to_owned());
        }
        Ok(plan)
    }
}

/// Why a frame of a print whose place in its plan could not be read is not
/// measured.
const NOT_PLACED: &str = "where the print stood in its plan could not be read";
