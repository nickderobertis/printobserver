//! The image a check is shown, chosen in one place.
//!
//! A frame is stored at the size the camera took it, and the operator's own
//! image read serves exactly that. What a supervision turn is shown — the
//! image attached to its prompt and the image a look answers — is whatever the
//! installed [`CheckImages`] makes of the stored frame, because every call of a
//! turn re-sends the images it holds. With none installed, a check is shown the
//! stored frame itself.
//!
//! What makes the image is told what it is for — a check, or a look — and
//! where the print stood in its own G-code when the check began, so that it can
//! draw that plan on the frame; it answers the image and one line saying what
//! that image is, which the turn's prompt carries.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use printobserver_printer_api::JobSnapshot;
use printobserver_supervisor_api::{ImageFallback, ImageKind, MeasuredFinding};
use printobserver_types::{EventBody, EventRecord, ImageRef, PrintId, Timestamp};

use crate::bed::CameraView;
use crate::gcode_index::GcodeIndex;
use crate::records::PrintRecord;
use crate::second_frame::SecondFrame;
use crate::supervisor::Supervisor;

/// What a check's image is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageUse {
    /// The image attached to a supervision turn's prompt: the print's next
    /// check is shown this one's frame as the previous.
    Check,
    /// The image a look answers, which moves no check along.
    Look,
}

/// Where a print stood in its own G-code: the index of its file, and the
/// job's file position in it.
#[derive(Debug, Clone)]
pub struct PlanPosition {
    /// The print's G-code index.
    pub index: Arc<GcodeIndex>,
    /// The job's file position, in bytes.
    pub file_position_bytes: u64,
}

/// One request for a check's image of a stored frame.
#[derive(Debug, Clone)]
pub struct CheckImageRequest<'a> {
    /// The print the image is of; none for a look at the printer.
    pub print_id: Option<PrintId>,
    /// Where the stored frame is.
    pub frame: &'a Path,
    /// The stored frame's SHA-256, as the image store names it: what a record
    /// of a judgement made on it names.
    pub frame_sha256: &'a str,
    /// Whether the frame is the configured camera's own rather than a
    /// detector's picture: only the camera's own frames are judged against its
    /// calibration.
    pub own_camera: bool,
    /// Whether the printer reported the print paused as the check began, its
    /// bed moved off the plan's height.
    pub paused: bool,
    /// How far below the plan's height the printer last reported its bed as
    /// the check began, when that is more than
    /// [`LOWERED_OVER_MM`](crate::bed::LOWERED_OVER_MM): the plan is then not
    /// drawn at a height the bed is not at.
    pub bed_lowered_mm: Option<f64>,
    /// When the frame was captured.
    pub captured_at: Timestamp,
    /// What the image is for.
    pub made_for: ImageUse,
    /// Where the print stood in its G-code, when its job is its own file and
    /// reported a position the index was read for.
    pub plan: Option<PlanPosition>,
    /// The record of the camera check the print started under, which it is
    /// drawn through from its first check; none when it started under none,
    /// or for a look at the printer.
    pub camera_check: Option<EventRecord>,
}

/// A check's image, and the line saying what it is.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownImage {
    /// The image's path.
    pub path: PathBuf,
    /// What the image is, and why it is that one, in one line; none when what
    /// made it says nothing.
    pub note: Option<String>,
    /// Whether it is the three-panel image, drawn from the print's plan,
    /// rather than a frame as the camera took it or scaled whole.
    pub composite: bool,
    /// Why it is the whole frame, when it is and what made it gave a reason.
    pub fallback: Option<ImageFallback>,
    /// When the earlier check's frame panel 3 shows was captured, for the
    /// three-panel image showing one; none for an empty panel 3 or a whole
    /// frame.
    pub earlier_captured_at: Option<Timestamp>,
    /// What the server measured on the frame that says the print is not going
    /// as planned.
    pub measured: Measured,
    /// What was judged of the frame making the image, each to be appended to
    /// the request's print's history in this order. Each names the stored
    /// frame it was made on.
    pub records: Vec<EventBody>,
    /// What its landmarks say of the camera, when the frame was judged for
    /// them.
    pub camera_view: Option<CameraView>,
}

impl ShownImage {
    /// An image that is a frame as it is, with nothing judged of it.
    #[must_use]
    pub const fn plain(path: PathBuf, note: Option<String>) -> Self {
        Self {
            path,
            note,
            composite: false,
            fallback: None,
            earlier_captured_at: None,
            measured: Measured::Nothing,
            records: Vec::new(),
            camera_view: None,
        }
    }

    /// Which image it is.
    #[must_use]
    pub const fn kind(&self) -> ImageKind {
        if self.composite {
            ImageKind::ThreePanel
        } else {
            ImageKind::WholeFrame
        }
    }
}

/// What was measured on a check's frame that says the print is not going as
/// planned.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Measured {
    /// Nothing of the kind.
    #[default]
    Nothing,
    /// A finding that stands on this frame: handed to the check's turn first,
    /// apart from the image's note.
    Found(MeasuredFinding),
    /// The part has moved, which one frame alone does not say: a second is
    /// measured against the same earlier one before the turn is told
    /// ([`crate::second_frame`]).
    Moved(MovedAgainst),
}

/// The measurement that found a check's part moved, which a second frame is
/// held to before the turn is told.
#[derive(Debug, Clone, PartialEq)]
pub struct MovedAgainst {
    /// Where the earlier check's frame both are measured against is stored.
    pub earlier: PathBuf,
    /// When that earlier frame was captured.
    pub earlier_at: Timestamp,
    /// What the first frame measured, as the log says it.
    pub first: String,
    /// How many moves the job must send past the first frame before the head
    /// has moved on from it.
    pub moves_on: usize,
    /// What else the first frame measured, which stands on its own when the
    /// second does not find the part moved.
    pub otherwise: Option<MeasuredFinding>,
}

/// What a second frame settled.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settled {
    /// What the turn is handed: that the part moved, what else was measured, or
    /// that the first frame's measurement is unconfirmed and the picture
    /// decides.
    pub finding: Option<MeasuredFinding>,
    /// What was judged of the second frame, as [`ShownImage::records`] is.
    pub records: Vec<EventBody>,
}

/// What makes a check's image of one stored frame.
pub trait CheckImages: Send + Sync {
    /// The path of the image a check of `print_id` — or a look at the printer,
    /// when it names none — is shown of the frame stored at `frame`, or why
    /// none could be made.
    ///
    /// # Errors
    ///
    /// Answers why the image could not be made: the frame unreadable, or the
    /// image unwritable.
    fn check_image(&self, print_id: Option<PrintId>, frame: &Path) -> Result<PathBuf, String>;

    /// The image one request is shown and the line saying what it is: by
    /// default [`check_image`](Self::check_image)'s, saying nothing.
    ///
    /// # Errors
    ///
    /// As [`check_image`](Self::check_image)'s.
    fn shown_image(&self, request: &CheckImageRequest<'_>) -> Result<ShownImage, String> {
        self.check_image(request.print_id, request.frame)
            .map(|path| ShownImage::plain(path, None))
    }

    /// What a turn is handed once a second frame was taken of a print whose
    /// check measured its part as moved, or could not be, `second` saying why.
    /// By default nothing: what measures no part as moved is never asked.
    fn settle_moved(
        &self,
        print_id: PrintId,
        against: &MovedAgainst,
        second: Result<&SecondFrame, &str>,
    ) -> Settled {
        let _ = (print_id, against, second);
        Settled::default()
    }

    /// Whether a check of `print_id` would be shown the three-panel image of a
    /// frame from the server's own camera: by default, never.
    fn composes(&self, print_id: PrintId) -> bool {
        let _ = print_id;
        false
    }

    /// Measure `print_id`'s growth only from frames checked after now: it
    /// waited at a planned change, and a frame from before the wait would
    /// count the wait as no growth. By default there is nothing to forget.
    fn restart_growth(&self, print_id: PrintId) {
        let _ = print_id;
    }
}

/// When an event's frame was captured: what the arrival knew, else what its
/// payload says, else when the event was received.
pub(crate) fn captured_at_of(event: &EventRecord, known: Option<Timestamp>) -> Timestamp {
    known
        .or_else(|| {
            event
                .body
                .payload
                .get("frame_captured_at")
                .cloned()
                .and_then(|value| printobserver_types::serde_json::from_value(value).ok())
        })
        .unwrap_or(event.received_at)
}

/// What re-judging a print's camera needs, read now.
#[derive(Debug, Clone)]
pub struct FreshView {
    /// A good frame from the configured camera, not yet stored, and the URL
    /// it came from; none when no camera is configured or none came.
    pub frame: Option<(String, printobserver_vision_api::FetchedImage)>,
    /// Where the print stands in its own G-code, when it is open and its job
    /// is its own file.
    pub plan: Option<PlanPosition>,
    /// Whether the printer reports the print paused.
    pub paused: bool,
    /// The record of the camera check the print started under, when it
    /// started under one.
    pub camera_check: Option<EventRecord>,
}

impl Supervisor {
    /// Read what re-judging one print's camera needs, now: a fresh frame,
    /// where the print stands in its plan, and whether it is paused. Nothing
    /// is written and nothing is asked of the printer but two reads.
    ///
    /// # Errors
    ///
    /// [`CoreError::NoSuchPrint`](crate::CoreError::NoSuchPrint) when nothing
    /// is held under that identifier, and the store's own error when the print
    /// could not be read.
    pub async fn fresh_view(&self, print_id: PrintId) -> Result<FreshView, crate::CoreError> {
        let print = self
            .stores()
            .prints
            .print(print_id)
            .await?
            .ok_or(crate::CoreError::NoSuchPrint { print_id })?;
        let job = self.read_job().await.ok();
        let paused = self
            .read_snapshot()
            .await
            .is_ok_and(|taken| taken.connection == printobserver_types::PrinterState::Paused);
        let plan = if print.ended_at.is_none() {
            self.plan_position(&print, job.as_ref()).await
        } else {
            None
        };
        let frame = self.fetch_camera_image(print_id).await;
        let camera_check = self.print_camera_check(print_id).await;
        Ok(FreshView {
            frame,
            plan,
            paused,
            camera_check,
        })
    }

    /// The record of the camera check one print started under: the one its
    /// `print_started` names, which the start held to being `aligned` on the
    /// manifest's sheet — never a manifest written afterwards, which no start
    /// checked. None when it names none, or when the log cannot be read, which
    /// leaves the print drawn as one naming none is.
    pub(crate) async fn print_camera_check(&self, print_id: PrintId) -> Option<EventRecord> {
        let named = self.print_started_of(print_id).await.ok()??.camera_check?;
        self.camera_check_record(named).await.ok().flatten()
    }

    /// What a check's line says of loose filament after a planned colour
    /// change: on that change's own check, and while the earlier check it is
    /// compared with is no later than that one — for a three-panel image its
    /// panel 3, empty or a frame captured no later than the change's own check
    /// was recorded ([`CHANGE_WASTE_CLAUSE`]); for a whole frame the print's
    /// previous check, which it must have had
    /// ([`WHOLE_FRAME_WASTE_CLAUSE`]). Nothing before any colour change, or
    /// when the print carried on is not known.
    pub(crate) async fn change_waste_clause(
        &self,
        print_id: PrintId,
        plan: &PlanPosition,
        kind: ImageKind,
        earlier_captured_at: Option<Timestamp>,
        at_change: bool,
    ) -> Option<&'static str> {
        let clause = match kind {
            ImageKind::ThreePanel => CHANGE_WASTE_CLAUSE,
            ImageKind::WholeFrame => WHOLE_FRAME_WASTE_CLAUSE,
        };
        let change = colour_change_read(plan)?;
        if at_change {
            return Some(clause);
        }
        let resumed_at = self.planned_change_resumed_at(print_id, change).await?;
        let predates = |earlier: Timestamp| earlier <= resumed_at;
        match kind {
            ImageKind::ThreePanel => earlier_captured_at.is_none_or(predates),
            ImageKind::WholeFrame => earlier_captured_at.is_some_and(predates),
        }
        .then_some(clause)
    }

    /// Install what makes every check's image. The first installation stands;
    /// answers whether this one did.
    pub fn install_check_images(&self, images: std::sync::Arc<dyn CheckImages>) -> bool {
        self.check_images.set(images).is_ok()
    }

    /// Where a print stood in its own G-code by a job read: nothing when the
    /// job runs another file, reported no position, or the file has no index.
    pub(crate) async fn plan_position(
        &self,
        print: &PrintRecord,
        job: Option<&JobSnapshot>,
    ) -> Option<PlanPosition> {
        let job = job?;
        if job.file_name.is_none() || job.file_name != print.file_name {
            return None;
        }
        let file_position_bytes = u64::try_from(job.file_position_bytes?).ok()?;
        let index = self.print_gcode_index(print.id).await?;
        Some(PlanPosition {
            index,
            file_position_bytes,
        })
    }

    /// The image a check is shown of one stored frame, and the line saying
    /// what it is: the stored frame itself when nothing that makes one is
    /// installed, or when what is installed could not make it, which is a
    /// check shown more than it needs rather than a check shown nothing.
    #[expect(
        clippy::too_many_arguments,
        reason = "each is one fact of the request the installed images are asked"
    )]
    pub(crate) async fn shown_image_of(
        &self,
        image: &ImageRef,
        print_id: Option<PrintId>,
        captured_at: Timestamp,
        made_for: ImageUse,
        plan: Option<PlanPosition>,
        own_camera: bool,
        paused: bool,
        bed_lowered_mm: Option<f64>,
    ) -> Option<ShownImage> {
        let stored = self.image_path(image).await?;
        let Some(images) = self.check_images.get() else {
            return Some(ShownImage::plain(stored, None));
        };
        let camera_check = match print_id {
            Some(print_id) => self.print_camera_check(print_id).await,
            None => None,
        };
        let request = CheckImageRequest {
            print_id,
            camera_check,
            frame: &stored,
            frame_sha256: &image.sha256,
            captured_at,
            made_for,
            plan,
            own_camera,
            paused,
            bed_lowered_mm,
        };
        let mut shown = images.shown_image(&request).unwrap_or_else(|error| {
            let message = format!("its check image could not be made: {error}");
            ShownImage {
                note: Some(format!(
                    "the frame as the camera took it, because {message}"
                )),
                fallback: Some(ImageFallback {
                    code: printobserver_supervisor_api::WholeFrameReasonCode::Refused,
                    message,
                }),
                ..ShownImage::plain(stored.clone(), None)
            }
        });
        let judged = std::mem::take(&mut shown.records);
        self.write_judged(print_id, judged).await;
        Some(shown)
    }

    /// Write down what was judged of a frame as the print's record, each
    /// naming the stored frame it was made on. A record the store refuses is
    /// said on the log and costs the check nothing: the image is shown either
    /// way.
    pub(crate) async fn write_judged(
        &self,
        print_id: impl Into<Option<PrintId>>,
        records: Vec<EventBody>,
    ) {
        let print_id = print_id.into();
        for body in records {
            let kind = body.kind.clone();
            if let Err(error) = self.write_body_with_frame(print_id, body, None).await {
                eprintln!("printobserver: a {kind} record could not be written: {error}");
            }
        }
    }
}

/// How far past a planned colour change a whole frame's colour is watched
/// rather than judged: its new layers are a thin band a whole frame shows too
/// small to judge until they pass this height.
pub const WHOLE_FRAME_COLOUR_WATCHED_MM: f64 = 5.0;

/// The last planned colour change a job standing at `position` has read
/// the line of.
fn last_colour_change(
    index: &GcodeIndex,
    position: u64,
) -> Option<crate::gcode_index::PlannedChange> {
    index
        .planned_changes()
        .into_iter()
        .filter(|change| change.kind == crate::gcode_index::PlannedChangeKind::ColorChange)
        .take_while(|change| change.offset_bytes <= position)
        .last()
}

/// The index of the last planned colour change a job standing at a plan
/// position has read the line of; none before any.
#[must_use]
pub fn colour_change_read(plan: &PlanPosition) -> Option<u32> {
    last_colour_change(&plan.index, plan.file_position_bytes).map(|change| change.index)
}

/// What a three-panel image's line says of loose filament when panel 3 is no
/// later than the check the print was given as it carried on from its last
/// planned colour change: that check's frame is taken as the job moves on,
/// before the change's purge waste is dropped, so against it all of that waste
/// looks new.
pub const CHANGE_WASTE_CLAUSE: &str = "; panel 3 is no later than the colour change's own check, \
     so loose filament on the sheet or its clips that panel 3 does not show was left by the \
     change, however much there is: no defect";

/// What a whole frame's line says of loose filament when the print's previous
/// check is no later than its last planned colour change's own check, or this
/// is that check: as [`CHANGE_WASTE_CLAUSE`] says of panel 3, but of the check
/// before, which a whole frame does not show. Replayed, the agent paused the
/// planned black of the two-colour print over the change's purge loops, read
/// against its memory of the checks before the change as grown.
pub const WHOLE_FRAME_WASTE_CLAUSE: &str = "; the check before this is no later than the colour \
     change's own, so loose filament on the sheet or its clips that check did not show was left \
     by the change, however much there is: no defect";

/// What a check's line says in place of a whole-frame reason an earlier check
/// of the print already told its turn, whose code and message it then omits.
pub const TOLD_FALLBACK: &str = "of the reason an earlier check already told";

/// What a check's image line says of colour after a planned colour change:
/// the millimetres and layers printed since the last colour change the job
/// has read, the colour that change loads, and whether colour is judged on
/// this check — never on the change's own check, whose few new layers are too
/// few to judge; on a three-panel check after it, always, by the part's top
/// layers in the close-up; and on a whole frame
/// only once those layers pass [`WHOLE_FRAME_COLOUR_WATCHED_MM`]. Nothing
/// before any colour change has been read, so a print that has made none is
/// told none of it.
#[must_use]
pub fn colour_clause(plan: &PlanPosition, kind: ImageKind, at_change: bool) -> Option<String> {
    let position = plan.file_position_bytes;
    let index = &plan.index;
    let change = last_colour_change(index, position)?;
    let first = usize::try_from(change.layer).ok()?;
    let below_mm = first
        .checked_sub(2)
        .and_then(|below| index.layer_z_mm(crate::toolpath::LayerRef::of_index(below)))
        .unwrap_or(0.0);
    let (layers, mm) = match index.layer_at(position) {
        Some(now) if now.index() + 1 >= first => {
            let top = index.layer_z_mm(now).unwrap_or(change.z_mm);
            (now.index() + 2 - first, (top - below_mm).max(0.0))
        }
        _ => (0, 0.0),
    };
    let named = change.named();
    let colour = change
        .color
        .unwrap_or_else(|| "the colour the change loads, which the file does not name".to_owned());
    // The plan draws walls red in panel 1. Replayed, a turn took a red part for
    // them, and the pale band laid before the change for the new layers, and
    // carried on: so it is told where to look and which layers are new.
    let judged = match kind {
        ImageKind::ThreePanel => format!(
            "colour is judged on this check, in panel 2, where red is plastic too, by the part's \
             top layers, never the band under them: those plainly not {colour} are a wrong spool: \
             pause"
        ),
        ImageKind::WholeFrame => format!(
            "colour is judged on this check: new layers in view plainly not {colour} are a wrong \
             spool: pause"
        ),
    };
    // Replayed, a turn told colour is not judged still described the new
    // layers' colour, wrongly; where it is not judged, the answer names none.
    let verdict = if at_change {
        "these new layers are too few to judge, so colour is not judged on this check: \
         answer disposition watch, whatever the colour looks, pausing on no colour and \
         naming no colour for them"
            .to_owned()
    } else if kind == ImageKind::WholeFrame && mm <= WHOLE_FRAME_COLOUR_WATCHED_MM {
        format!(
            "on a whole frame colour is not judged until the new layers pass \
             {WHOLE_FRAME_COLOUR_WATCHED_MM:.0} mm: answer disposition watch, whatever the \
             colour looks, pausing on no colour and naming no colour for them"
        )
    } else {
        judged
    };
    let layer_word = if layers == 1 { "layer" } else { "layers" };
    Some(format!(
        "; since {named}, quoted so, never by the layer printing now, {mm:.1} mm and {layers} \
         {layer_word} have printed; {verdict}"
    ))
}
