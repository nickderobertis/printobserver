//! The image every check is shown, made of the frame the camera gave.
//!
//! The one place that chooses it ([`PanelImages`]). A check of a print is shown
//! `printobserver-panels`' three-panel check image when that image can be
//! trusted: a calibration is configured, the print's G-code index names the
//! object being laid and the layer at the check's file position, the print's
//! first-layer alignment `Passed`, and the frame passes the composer's
//! resolution, stream and drift checks. Every other check, and every look at
//! the printer, is shown the whole frame scaled to [`WHOLE_FRAME_WIDTH`] by
//! [`WHOLE_FRAME_HEIGHT`] and never cropped ([`WholeFrames`]). Either way the
//! image is written under `<state_dir>/check-images/` while the stored frame
//! keeps the camera's size, and one line says which image it is and why.
//!
//! A check shown the three-panel image is also measured against the newest
//! earlier check's frame at least [`MIN_RISE_MM`] below it in the plan
//! ([`measure_growth`]). When the parts this layer lays sit where that frame
//! had them, carried down with the bed, the turn is handed that finding
//! ([`not_grown_finding`]): a stall shows as a few pixels between a drawn line
//! and a part's top, which the eye misreads, and the measurement does not.
//!
//! It is measured against the previous check's frame, panel 3's, as well
//! ([`printobserver_panels::place`]). When this layer's sent walls in view lie
//! on bare sheet where that frame had the part, the turn is handed that
//! finding ([`moved_finding`]): a part pushed off its walls was once read as a
//! head in the way, and once as nothing new just after a person resumed the
//! print. Nothing is said when the measurement finds no such thing or cannot
//! tell: it never says a part is in place.
//!
//! One frame alone does not say a part has moved: a black part in shadow was
//! once measured so and its healthy print paused. The core takes a second
//! frame once the head has moved on, and [`CheckImages::settle_moved`]
//! measures it against the same earlier frame. Both saying moved is the
//! finding. Anything else leaves the first unconfirmed, whether no second can be
//! had or measured, it reads between the two, or it reads as the part in place
//! ([`Place::in_place`]): the turn is told so ([`unconfirmed_finding`]) and
//! judges the picture itself. A second reading in place is not left unsaid,
//! because a jar top that really came loose, lying partly over its place again,
//! read so too, and an agent told nothing of it watched it.
//!
//! A finding is handed apart from the image's line, ahead of it, rather than
//! at that line's end: said there, the agent read it, judged the frame by eye
//! instead and carried on with a print that had stopped growing.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use std::sync::Arc;

use printobserver_core::check_image::PlanPosition;
use printobserver_core::{
    CameraView, CheckImageRequest, CheckImages, GcodeIndex, ImageUse, LayerRef, Measured,
    MovedAgainst, SecondFrame, Settled, ShownImage,
};
use printobserver_panels::growth::MIN_RISE_MM;
use printobserver_panels::occlusion::QUEUED_MOVES;
use printobserver_panels::{
    CameraCalibration, CheckImage, CheckImageInputs, ComposeError, GrowthInputs, Place,
    SheetEdgesInputs, WHOLE_FRAME_HEIGHT, WHOLE_FRAME_WIDTH, compose_check_image, measure_growth,
    sheet_edges, whole_frame,
};
use printobserver_types::{EventBody, PrintId, Timestamp};

use printobserver_panels::{InconclusiveReason, ViewCorrection, ViewOutcome};
use printobserver_supervisor_api::{
    ImageFallback, MeasuredFinding, MeasuredFindingKind, NOT_CONFIRMED, WholeFrameReasonCode,
};

use crate::alignment::{
    AlignmentFailure, AlignmentJudging, Alignments, CheckedFrame, Judged, Judging, LastCheckImage,
    PreviousCheck, PrintAlignment, failure_sentence,
};

/// How many scaled frames this process has begun writing, which names each
/// write's partial file apart from any other's.
static WRITES: AtomicU64 = AtomicU64::new(0);

/// The directory under the state directory check images are written in.
pub const CHECK_IMAGES_DIRECTORY: &str = "check-images";

/// Every check shown the whole frame, scaled.
#[derive(Debug, Clone)]
pub struct WholeFrames {
    /// Where the scaled frames are written.
    directory: PathBuf,
}

impl WholeFrames {
    /// Write scaled frames under one state directory.
    #[must_use]
    pub fn under(state_dir: &Path) -> Self {
        Self {
            directory: state_dir.join(CHECK_IMAGES_DIRECTORY),
        }
    }

    /// Where the scaled copy of one stored frame is written: named for the
    /// stored frame's own directory and file, which name it uniquely.
    fn destination(&self, frame: &Path) -> PathBuf {
        let named = |part: Option<&std::ffi::OsStr>| {
            part.map_or_else(String::new, |part| part.to_string_lossy().into_owned())
        };
        let parent = named(frame.parent().and_then(Path::file_name));
        let file = named(frame.file_name());
        self.directory.join(format!(
            "{parent}-{file}-{WHOLE_FRAME_WIDTH}x{WHOLE_FRAME_HEIGHT}.jpg"
        ))
    }
}

impl WholeFrames {
    /// Where the image of one stored frame with its sheet's edges is written.
    ///
    /// The image whose panel 1 is dimmed beyond the sheet and the one whose is
    /// not are named apart, so an image already written is answered with the
    /// line that says which it is.
    fn sheet_edges_destination(&self, frame: &Path, dimmed: bool) -> PathBuf {
        let scaled = self.destination(frame);
        let stem = scaled
            .file_stem()
            .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
        let kind = if dimmed { "" } else { "-undimmed" };
        self.directory.join(format!("{stem}{kind}-sheet-edges.jpg"))
    }
}

impl CheckImages for WholeFrames {
    fn check_image(&self, _print_id: Option<PrintId>, frame: &Path) -> Result<PathBuf, String> {
        let destination = self.destination(frame);
        if destination.is_file() {
            return Ok(destination);
        }
        let bytes = std::fs::read(frame)
            .map_err(|error| format!("{} is unreadable: {error}", frame.display()))?;
        let scaled = whole_frame(&bytes).map_err(|error| error.to_string())?;
        if !scaled.scaled {
            return Ok(frame.to_path_buf());
        }
        write_image(&self.directory, &destination, &scaled.jpeg)?;
        Ok(destination)
    }
}

/// Write one check image — a scaled frame or a three-panel image — under
/// `directory` at `destination`, beside its name first
/// and moved onto it, so a reader never opens a half-written image.
fn write_image(directory: &Path, destination: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::create_dir_all(directory)
        .map_err(|error| format!("{} cannot be made: {error}", directory.display()))?;
    let partial = destination.with_extension(format!(
        "{}-{}.partial",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let written =
        std::fs::write(&partial, bytes).and_then(|()| std::fs::rename(&partial, destination));
    written.map_err(|error| {
        // Whatever was written is no image a reader may open.
        let _ = std::fs::remove_file(&partial);
        format!("{} cannot be written: {error}", destination.display())
    })
}

/// The first words of every line saying a check was shown the three-panel
/// image, which the real-print suite's record reads the image's kind from.
pub const COMPOSITE_NOTE: &str = "the three-panel check image";

/// The first words of every line saying a check was shown the whole frame.
pub const WHOLE_FRAME_NOTE: &str = "the whole camera frame";

/// Why a check is shown the whole frame rather than the three-panel image.
#[derive(Debug, Clone, PartialEq)]
pub enum WholeFrameReason {
    /// No print is named: a look at the printer, before, between or after
    /// prints, a start's bed check among them.
    NoPrint,
    /// No camera calibration is configured.
    NoCalibration,
    /// No camera snapshot address is configured, so the frame's stream is
    /// unknown.
    NoStream,
    /// The job is not the print's file, reported no position, or its file has
    /// no index.
    NoPosition,
    /// The print's G-code names no extruded object, or none laid yet, at the
    /// check's file position.
    NoObject,
    /// It names no layer there.
    NoLayer,
    /// The layer's planned toolpath could not be read from the print's spool.
    ToolpathUnread(String),
    /// The print's first-layer alignment is not decided yet.
    AlignmentPending,
    /// The frame the print's first-layer alignment was last judged on could
    /// not tell where the layer lies; a later check's is judged again.
    AlignmentInconclusive(InconclusiveReason),
    /// The print's G-code lays no object to align.
    AlignmentUnavailable,
    /// The print's first-layer alignment failed.
    AlignmentFailed(AlignmentFailure),
    /// Fewer than two landmarks are found, so whether the camera shifted is
    /// unknown.
    LandmarksNotFound(String),
    /// The camera moved since the print's correction was taken.
    ViewRefitRejected(String),
    /// The landmarks show the camera has moved since its calibration, so the
    /// plan cannot be drawn reliably on its frames, whatever correction a pass
    /// took: a translation cannot repair a camera that has turned.
    CalibrationStale,
    /// The frame is not the calibration's size or stream.
    FrameMismatch(String),
    /// The printer reports the print paused, its bed moved off the plan's
    /// height.
    Paused,
    /// The composer refused this frame.
    Refused(ComposeError),
    /// The printer reports its bed this many millimetres below the plan's
    /// height, more than [`LOWERED_OVER_MM`](printobserver_core::LOWERED_OVER_MM).
    BedLowered(f64),
}

impl WholeFrameReason {
    /// The reason as a code.
    #[must_use]
    pub const fn code(&self) -> WholeFrameReasonCode {
        match self {
            Self::NoPrint => WholeFrameReasonCode::NoPrint,
            Self::NoCalibration => WholeFrameReasonCode::NoCalibration,
            Self::NoStream => WholeFrameReasonCode::NoStream,
            Self::NoPosition => WholeFrameReasonCode::NoPosition,
            Self::NoObject => WholeFrameReasonCode::NoObject,
            Self::NoLayer => WholeFrameReasonCode::NoLayer,
            Self::ToolpathUnread(_) => WholeFrameReasonCode::ToolpathUnread,
            Self::AlignmentPending => WholeFrameReasonCode::AlignmentPending,
            Self::AlignmentInconclusive(_) => WholeFrameReasonCode::AlignmentInconclusive,
            Self::AlignmentUnavailable => WholeFrameReasonCode::AlignmentUnavailable,
            Self::AlignmentFailed(_) => WholeFrameReasonCode::AlignmentFailed,
            Self::LandmarksNotFound(_) | Self::Refused(ComposeError::DriftUnverified) => {
                WholeFrameReasonCode::LandmarksNotFound
            }
            Self::ViewRefitRejected(_) | Self::Refused(ComposeError::CameraMoved { .. }) => {
                WholeFrameReasonCode::ViewRefitRejected
            }
            Self::FrameMismatch(_) | Self::Refused(ComposeError::FrameMismatch { .. }) => {
                WholeFrameReasonCode::FrameMismatch
            }
            Self::CalibrationStale => WholeFrameReasonCode::CalibrationStale,
            Self::Paused => WholeFrameReasonCode::Paused,
            Self::Refused(_) => WholeFrameReasonCode::Refused,
            Self::BedLowered(_) => WholeFrameReasonCode::BedLowered,
        }
    }
}

impl core::fmt::Display for WholeFrameReason {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoPrint => formatter
                .write_str("no print is named, so there is no planned toolpath to draw on it"),
            Self::NoCalibration => formatter.write_str("no camera calibration is configured"),
            Self::NoStream => formatter.write_str(
                "no camera snapshot address is configured, so the frame's stream is unknown",
            ),
            Self::NoPosition => formatter.write_str(
                "the print's G-code index gives no file position for this check",
            ),
            Self::NoObject => formatter.write_str(
                "the print's G-code names no extruded object laid at this point",
            ),
            Self::NoLayer => formatter.write_str("the print's G-code names no layer at this point"),
            Self::ToolpathUnread(detail) => write!(
                formatter,
                "the layer's planned toolpath could not be read from the print's spool: {detail}"
            ),
            Self::AlignmentPending => formatter.write_str(
                "the print's first-layer alignment is pending: its first object layer is not down, or no frame of it has been judged yet",
            ),
            Self::AlignmentInconclusive(why) => write!(
                formatter,
                "the print's first-layer alignment is inconclusive on the frame judged last: {}, so a later check's frame is judged again; this is no evidence of a defect",
                match why {
                    InconclusiveReason::Covered => "the toolhead covers the part, which sits hidden under the head on this frame",
                    InconclusiveReason::NotClearlyFound => "the printed first layer was not clearly found",
                }
            ),
            Self::AlignmentUnavailable => {
                formatter.write_str("the print's G-code lays no object to align")
            }
            Self::AlignmentFailed(failure) => write!(
                formatter,
                "the print's first-layer alignment failed: {}",
                failure_sentence(failure)
            ),
            Self::LandmarksNotFound(reason) | Self::ViewRefitRejected(reason) | Self::FrameMismatch(reason) => {
                formatter.write_str(reason)
            }
            Self::CalibrationStale => formatter.write_str(CALIBRATION_STALE),
            Self::Paused => formatter.write_str(
                "the printer reports the print paused, so its bed may stand off the plan's height and nothing is drawn",
            ),
            Self::Refused(error) => error.fmt(formatter),
            Self::BedLowered(lowered_mm) => write!(
                formatter,
                "the bed stands {lowered_mm:.0} mm below the plan's height, lowered as the printer lowers it while it waits stopped or paused, which is expected while it waits; the part looks lower and smaller for it, so compare nothing in it with a frame taken at the plan's height, only `camera_view` says whether the camera moved, and no plan is drawn at a height the bed is not at; while it waits, ask no pause: one asked now stops the print again once a person continues it"
            ),
        }
    }
}

/// Why a check of a camera that has moved since its calibration is shown the
/// whole frame.
pub const CALIBRATION_STALE: &str = "the camera has moved since its calibration, so the outline cannot be drawn reliably; recalibrate this camera";

/// How far the plan may rise, in millimetres, past a frame a check is compared
/// against before a part not plainly higher on a whole frame shown for the
/// camera's own sake is grounds to pause. On the two-colour print's stale
/// camera, the box's rise of 1.8 and 4.0 mm was read by eye as none, and the
/// healthy print paused; a part that stops growing for longer than this still
/// is.
pub const UNSEEN_RISE_BOUND_MM: f64 = 5.0;

/// Where the line of a whole frame shown because the toolhead covers the part
/// says the part belongs, outside the reason itself: the reason is told once
/// a print and named no more, and this stays on every check it holds for. On
/// the live print the agent read bare sheet beside the head as a part gone,
/// and on the two-colour print it took the open sheet for the part's place.
pub const COVERED_CLAUSE: &str = "; the part's planned place is under the head, so open sheet elsewhere is not where it belongs, and bare sheet beside the head alone is no sign the part is gone, but a part seen moved, loose or in spaghetti is";

/// The line saying a check was shown the whole frame, and why.
///
/// It says no plan is drawn on it, whatever the reason: the skill calls the
/// lines on a composed image the plan, and on the first check of a healthy
/// print the agent took the white marks printed on the sheet for them, and
/// judged the part's place against lines no plan drew.
///
/// A whole frame shown because the camera moved since its calibration, or
/// because the first layer was not clearly found, carries the bound
/// [`UNSEEN_RISE_BOUND_MM`] on judging a rise by eye; every other whole frame
/// keeps the skill's own rule.
#[must_use]
pub fn whole_frame_note(reason: &WholeFrameReason) -> String {
    let bound = match reason {
        WholeFrameReason::CalibrationStale | WholeFrameReason::AlignmentInconclusive(_) => format!(
            "; on this frame a part that is not plainly higher is no grounds to pause on its own until the plan's rise since the frame it is compared against exceeds {UNSEEN_RISE_BOUND_MM:.0} mm"
        ),
        _ => String::new(),
    };
    let covered = if matches!(
        reason,
        WholeFrameReason::AlignmentInconclusive(InconclusiveReason::Covered)
    ) {
        COVERED_CLAUSE
    } else {
        ""
    };
    format!(
        "{WHOLE_FRAME_NOTE}, scaled to fit {WHOLE_FRAME_WIDTH}x{WHOLE_FRAME_HEIGHT} and uncropped, with no plan drawn on it, because {reason}{covered}{bound}"
    )
}

/// What the line of a look at the printer adds when the frame shows no sheet
/// to cut a close-up of its edges from.
pub const NO_SHEET_CLAUSE: &str = "; no sheet was found in it, so nothing in it is dimmed and no close-up of the sheet's edges is shown";

/// What the line of a look at the printer says of panel 3: each of the
/// sheet's corners as the frame shows it, enlarged, so a pale strand by a
/// clip — a few grey levels off the sheet and no hue, less than a clear sheet
/// varies by — is looked at close rather than noticed in a wide view. It says
/// what such a strand looks like there and what does not look like it: an
/// agent shown the pale strand at the right corner once took it for the
/// sheet's logo washed out by glare and started the print.
pub const CORNERS_CLAUSE: &str = "; panel 3 under that is each of the sheet's corners the frame shows, where its clips stand, as the frame shows it at four times panel 1's scale or more, cut from the full frame: a strand by a clip, however pale, is a band with edges running along the rim there, and is debris; the sheet's logo, holes and glare make no such band";

/// What the line of a look at the printer ends with when the sheet's whole
/// outline was found, and panel 1 is dimmed beyond it.
pub const DIMMED_CLAUSE: &str = "; panel 1 is dimmed beyond the sheet and its clips, because only what lies on the sheet or its clips counts";

/// What the line of a look at the printer ends with when a sheet was found but
/// not its whole outline — part of it behind the gantry, say — and panel 1 is
/// dimmed nowhere. It says outright that sheet is hidden: an agent left to
/// weigh a beam across the sheet against a beam over its rim once started a
/// print over sheet the gantry hid. Over every recorded start frame the whole
/// outline is found on each clear bed and on no part-hidden one.
pub const NOT_WHOLE_CLAUSE: &str = "; the sheet's whole outline was not found in it, so sheet a part could sit on is hidden, and this frame cannot show the bed clear; nothing in panel 1 is dimmed";

/// The line saying a look at the printer was shown the whole frame over a
/// close-up of the sheet's edges and clips, and whether panel 1 is dimmed
/// beyond the sheet and its clips. It begins as every whole frame's line
/// does, because panel 1 is that frame, scaled the same way.
#[must_use]
pub fn sheet_edges_note(reason: &WholeFrameReason, dimmed: bool) -> String {
    let dimming = if dimmed {
        DIMMED_CLAUSE
    } else {
        NOT_WHOLE_CLAUSE
    };
    format!(
        "{WHOLE_FRAME_NOTE}, scaled to fit {WHOLE_FRAME_WIDTH}x{WHOLE_FRAME_HEIGHT} and uncropped, because {reason}, as panel 1; panel 2 under it is a close-up of the sheet's edges and clips at twice that scale, cut from the full frame, each edge unrolled into a strip named by the way it faces, outside up and sheet down{CORNERS_CLAUSE}{dimming}"
    )
}

/// What a check's note says of the drawing before it says what a part off it
/// means: an agent shown a part off its walls otherwise explains the
/// difference as the camera or the bed having shifted in view.
const CAMERA_HOLDS: &str = "the camera holds still and the drawing follows the bed, so ";

/// The share of a layer's path, in whole percent, at or above which the head
/// and gantry are said to be able to hide the part: nearly all of it lies
/// where the head may stand, so a frame may show too little of it to judge
/// whether it is there or has risen.
pub const PART_HIDDEN_PERCENT: u8 = 90;

/// What a check's note says first when the head and gantry may hide the part:
/// that a part the frame does not show is neither of the two things an agent
/// shown a covered part otherwise reads into it, and whose word decides them.
///
/// The share is measured over every place along the queued moves the head may
/// stand, not where the frame shows it, so the part is often in plain view: the
/// note never says it is hidden, and says plastic in view is judged, its colour
/// included, so a part shown plainly the wrong colour is not read as hidden.
#[must_use]
pub fn part_hidden_note(hidden_percent: u8) -> String {
    format!(
        "the head may hide the part: wherever along its queued moves the head stands, the head/gantry may cover {hidden_percent}% of this layer, so a part this frame does not show is neither missing nor not risen; only the server's own measurement can say either; plastic in view, in panel 2 above all, is judged as ever, its colour included; "
    )
}

/// What the line says of an empty panel 3: no earlier frame is at hand, so
/// nothing in view is absent from it or new. A strand is a defect only where
/// panel 3 lacks it or it grows, and an agent shown a black part's lit wall
/// edge across its open top on the print's first check, with nothing to hold it
/// against, once read the empty panel as the strand being new and paused a
/// healthy print.
pub const NO_EARLIER_FRAME: &str = "panel 3 empty, no earlier frame at hand, so nothing in view is absent from it or new: a strand on or in the part is no clear defect for being there alone";

/// The line saying a check or a look was shown the three-panel image of the
/// frame captured at `current_at`, beside the frame `previous_at` names: panel
/// 3 empty when no earlier check's frame is at hand — the print's first check,
/// or one whose earlier frame is gone from the store.
///
/// A check's names which frame each panel is and when each was captured, and
/// says what the skill says: the camera holds still and the drawing follows
/// the bed, so a part off it has moved unless strongly shown otherwise, and no
/// later frame undoes it. A turn handed a check's image decides on it, with no look to
/// stall on, so this is what it decides from. A look's says only what each
/// panel is.
///
/// A check whose layer the head and gantry hide at least [`PART_HIDDEN_PERCENT`]
/// of, by `hidden_percent`, has no part in view to hold against its walls: its
/// note says so first, in [`part_hidden_note`], and leaves out what a part off
/// its walls means.
#[must_use]
pub fn composite_note(
    made_for: ImageUse,
    current_at: Timestamp,
    previous_at: Option<Timestamp>,
    hidden_percent: Option<u8>,
) -> String {
    let hidden =
        hidden_percent.filter(|share| made_for == ImageUse::Check && *share >= PART_HIDDEN_PERCENT);
    let (current, previous, moved) = match (made_for, previous_at) {
        (ImageUse::Look, at) => (
            "this layer's planned toolpath drawn on the frame".to_owned(),
            if at.is_none() {
                NO_EARLIER_FRAME.to_owned()
            } else {
                "panel 3 the previous check's frame".to_owned()
            },
            String::new(),
        ),
        (ImageUse::Check, None) => (
            format!(
                "this check's frame, captured {current_at}, with this layer's planned toolpath drawn"
            ),
            NO_EARLIER_FRAME.to_owned(),
            format!(
                "; {CAMERA_HOLDS}a part off its drawn walls in panel 1 has moved unless strongly shown otherwise; no later frame undoes that"
            ),
        ),
        (ImageUse::Check, Some(at)) => (
            format!(
                "this check's frame, captured {current_at}, with this layer's planned toolpath drawn"
            ),
            format!("panel 3 the last check's frame, captured {at}"),
            format!(
                "; {CAMERA_HOLDS}a part off its drawn walls in panel 1, or moved since panel 3, has moved unless strongly shown otherwise; no later frame undoes that"
            ),
        ),
    };
    let (first, moved) = match hidden {
        Some(share) => (part_hidden_note(share), String::new()),
        None => (String::new(), moved),
    };
    format!(
        "{COMPOSITE_NOTE}, {}x{}: {first}panel 1 {current}, panel 2 {PANEL_TWO}, {previous}{moved}",
        printobserver_panels::compose::PANEL_WIDTH,
        printobserver_panels::compose::IMAGE_HEIGHT
    )
}

/// What a three-panel image's line says panel 2 is: a close-up with nothing
/// drawn on it, so a turn never reads its colour as the plan's drawing in
/// panel 1, as the bubbler's red walls were read on the live print.
pub const PANEL_TWO: &str =
    "a close-up of the part with nothing drawn, so any colour in it is plastic";

/// What every measured finding ends with: that it is a measurement the eye
/// does not overrule, and what an answer past it must do.
pub const NOT_FOR_THE_EYE: &str = "; this is a measurement, not a judgement by eye, and nothing the image seems to show overrules it: pause or cancel the print now, or escalate it to a person";

/// The finding handed to a check whose measurement finds the parts this layer
/// lays have not grown since the frame captured at `since`, `rise_mm` lower in
/// the plan: the skill's own words for it, `not risen as planned`.
#[must_use]
pub fn not_grown_finding(since: Timestamp, rise_mm: f64) -> MeasuredFinding {
    MeasuredFinding {
        kind: MeasuredFindingKind::StoppedGrowing,
        measured_against: since,
        says: format!(
            "measured by the server on this check's frame against the check frame captured {since}, {rise_mm:.1} mm lower in the plan: the parts this layer lays have not risen as planned, sitting where that frame had them, carried down with the bed, so nothing has been laid on them since{NOT_FOR_THE_EYE}"
        ),
    }
}

/// The finding handed to a check whose layer's sent walls in view lie on bare
/// sheet where the check frame captured at `since` had the part: the skill's
/// own words for a moved part, `off its walls or place`.
#[must_use]
pub fn moved_finding(since: Timestamp) -> MeasuredFinding {
    MeasuredFinding {
        kind: MeasuredFindingKind::PartMoved,
        measured_against: since,
        says: format!(
            "measured by the server on this check's frame against the check frame captured {since}: this layer's walls in view lie on bare sheet where that frame had the part, so the part is off its walls and its place is empty: it has moved{NOT_FOR_THE_EYE}"
        ),
    }
}

/// An earlier check's stored frame, when it is still there and decodes.
fn earlier_frame(frame: &Path) -> Option<Vec<u8>> {
    std::fs::read(frame)
        .ok()
        .filter(|bytes| whole_frame(bytes).is_ok())
}

/// The print's height in its plan at a check's position.
fn plan_z(plan: &PlanPosition) -> Option<f64> {
    plan.index
        .layer_at(plan.file_position_bytes)
        .and_then(|layer| plan.index.layer_z_mm(layer))
}

/// What a check is handed when its frame was measured as showing the part
/// moved, against the check frame captured at `since`, and no second frame
/// settled it, for `why`: that it is unconfirmed, that the picture decides,
/// and what in it does. Left to look again, an agent held the part's edge in
/// the close-up to the last check's frame, which are drawn at two scales, and
/// watched a part standing clear of its walls.
#[must_use]
pub fn unconfirmed_finding(since: Timestamp, why: &str) -> MeasuredFinding {
    MeasuredFinding {
        kind: MeasuredFindingKind::PartMoved,
        measured_against: since,
        says: format!(
            "{NOT_CONFIRMED}: on this check's frame, against the check frame captured {since}, this layer's walls in view read as bare sheet where that frame had the part, and no second frame settled it: {why}; a dark part in shadow can read so in its place, so look at the picture again and judge it, by panel 1: where bare sheet shows under any of its drawn walls clear of the head, or the part stands beside them, the part has moved: pause; where plastic, however dark, is under them, it has not: carry on by what else the picture shows"
        ),
    }
}

/// Why a second frame reading between in place and moved settles nothing.
pub const BETWEEN: &str = "the second read between in place and moved, as a loose part dragged partly back over its place can";

/// Why a second frame reading as the part in place withdraws the first but
/// does not settle that nothing moved.
pub const READ_IN_PLACE: &str = "the second read as the part in its place, as one that never moved does, and as a loose part dragged partly back over its place can";

/// One place measurement, as the log says it.
fn place_said(place: &Place) -> String {
    format!(
        "{} of {} samples that had the part show bare sheet, of {} read: {}",
        place.emptied,
        place.had_part,
        place.samples,
        if place.moved() { "moved" } else { "no verdict" }
    )
}

/// What a second frame is held to when this one shows the part left its place
/// since the previous check's frame, `earlier`; nothing otherwise. Each
/// measurement made is said on the log.
fn moved_measured(
    print_id: PrintId,
    composed: &CheckImage,
    earlier: Option<&PreviousCheck>,
) -> Option<MovedAgainst> {
    let (place, earlier) = (composed.place?, earlier?);
    let first = place_said(&place);
    let since = earlier.captured_at;
    eprintln!(
        "printobserver: print {print_id}: place against the check frame captured {since}: {first}"
    );
    place.moved().then(|| MovedAgainst {
        earlier: earlier.frame.clone(),
        earlier_at: since,
        first,
        moves_on: QUEUED_MOVES,
        otherwise: None,
    })
}

/// What a check image is composed from, beyond the frames: the print's plan at
/// one file position.
#[derive(Debug, Clone, Copy)]
pub struct PlanAt<'a> {
    /// The print's G-code index, its toolpaths read from its spool.
    pub index: &'a GcodeIndex,
    /// The check's file position.
    pub file_position_bytes: u64,
}

/// Compose the three-panel check image of one frame at one file position, as
/// every check of a print whose alignment passed is shown it, through the
/// print's correction when one is given: the active
/// object at that position, the layer there — and, when that layer lays
/// supports alone, the nearest object layer below it — over the frame, with
/// `previous` as panel 3.
///
/// # Errors
///
/// [`WholeFrameReason`] naming what the index lacks at that position, or the
/// composer's own refusal.
pub fn compose_at(
    plan: PlanAt<'_>,
    current: (&[u8], Timestamp),
    previous: Option<(&[u8], Timestamp)>,
    camera_snapshot_url: &str,
    calibration: &CameraCalibration,
    correction: Option<&ViewCorrection>,
) -> Result<CheckImage, WholeFrameReason> {
    let index = plan.index;
    let position = plan.file_position_bytes;
    let active_object = index
        .object_at(position)
        .filter(|object| *object < index.object_outlines().len())
        .ok_or(WholeFrameReason::NoObject)?;
    let layer = index.layer_at(position).ok_or(WholeFrameReason::NoLayer)?;
    let print_z_mm = index.layer_z_mm(layer).ok_or(WholeFrameReason::NoLayer)?;
    let unread =
        |error: printobserver_core::SpoolError| WholeFrameReason::ToolpathUnread(error.to_string());
    let toolpath = index.layer_toolpath(layer).map_err(unread)?;
    let below = if toolpath.carries_object_extrusion() {
        None
    } else {
        index
            .object_layer_at_or_below(layer)
            .map(|below| index.layer_toolpath(below))
            .transpose()
            .map_err(unread)?
    };
    let facts = index.layer_facts(position, &toolpath);
    // Where the plan has had the nozzle over the moves the printer may still
    // hold: a spool that cannot be read for it leaves the head unplaced, which
    // the text says, rather than the check without its image.
    let head_trail_mm = index
        .planned_heads_before(position, QUEUED_MOVES)
        .ok()
        .flatten()
        .map(|heads| heads.trail)
        .unwrap_or_default();
    compose_check_image(&CheckImageInputs {
        current_jpeg: current.0,
        current_at: current.1,
        camera_snapshot_url,
        previous,
        outlines: index.object_outlines(),
        active_object,
        toolpath: &toolpath,
        object_layer_below: below.as_ref(),
        print_z_mm,
        calibration,
        correction,
        file_position_bytes: Some(position),
        facts: facts.as_ref(),
        head_trail_mm: &head_trail_mm,
        // The printer reports no head position while it prints: the watch's
        // own reads are of an idle printer, and the firmware answers a
        // position query with where its queue ends, not where the head is.
        reported_head_mm: None,
    })
    .map_err(WholeFrameReason::Refused)
}

/// What a check's line adds of panel 1: the lines the turn is told of its
/// drawing, which the image itself carries no text of.
#[must_use]
pub fn panel_one_clause(text: &[String]) -> String {
    if text.is_empty() {
        return String::new();
    }
    format!("; panel 1: {}", text.join("; "))
}

/// What a check's line adds where the file stands more separate pieces on the
/// bed than it labels objects: that each is planned, whatever this layer draws of
/// it, and may have been under the head at the last check.
///
/// The facts list a file's objects, and parts sliced from one model file are one
/// object however far apart they stand. An agent told of one object, on a layer
/// drawing two specks of its second piece, once read that piece as debris fallen
/// since the last check, whose frame had the head over it, and paused a healthy
/// print. Empty for every other file.
///
/// # Errors
///
/// [`WholeFrameReason::ToolpathUnread`] when the first layer cannot be read back,
/// as for any other layer the check image needs.
fn pieces_clause(index: &GcodeIndex) -> Result<String, WholeFrameReason> {
    let pieces = index
        .layer_toolpath(LayerRef::of_index(0))
        .map_err(|error| WholeFrameReason::ToolpathUnread(error.to_string()))?
        .separate_pieces();
    if pieces <= index.object_outlines().len().max(1) {
        return Ok(String::new());
    }
    Ok(format!(
        "; the plan stands {pieces} separate pieces on the bed, whatever objects the facts list; this layer may draw little of one, and one the head covered in panel 3 is not new"
    ))
}

/// Why a judged frame of a print whose plan places it may not be drawn on.
///
/// A frame whose landmarks have moved from the calibration is drawn on not at
/// all, though they agree with the correction in force: on the first shifted
/// print the projection stood 1 to 31 px off the part, growing with height and
/// toward the back, which no translation removes.
fn refusal_of(judged: &Judged) -> Result<(), WholeFrameReason> {
    if let Some(reason) = &judged.rejected {
        return Err(WholeFrameReason::ViewRefitRejected(reason.clone()));
    }
    if judged.camera_check.is_some() {
        return refusal_under_check(judged);
    }
    match &judged.alignment {
        PrintAlignment::Passed { .. } => {}
        PrintAlignment::Pending => {
            return Err(judged.inconclusive.map_or(
                WholeFrameReason::AlignmentPending,
                WholeFrameReason::AlignmentInconclusive,
            ));
        }
        PrintAlignment::Unavailable => return Err(WholeFrameReason::AlignmentUnavailable),
        PrintAlignment::Failed { reason } => {
            return Err(WholeFrameReason::AlignmentFailed(reason.clone()));
        }
    }
    if let Some(reason) = &judged.mismatch {
        return Err(WholeFrameReason::FrameMismatch(reason.clone()));
    }
    let said = |reason: &Option<String>| reason.clone().unwrap_or_default();
    match &judged.view {
        Some((ViewOutcome::LandmarksNotFound, reason)) => {
            Err(WholeFrameReason::LandmarksNotFound(said(reason)))
        }
        Some((ViewOutcome::ViewRefitRejected, reason)) => {
            Err(WholeFrameReason::ViewRefitRejected(said(reason)))
        }
        Some((ViewOutcome::FrameMismatch, reason)) => {
            Err(WholeFrameReason::FrameMismatch(said(reason)))
        }
        Some((ViewOutcome::Refit, _)) => Err(WholeFrameReason::CalibrationStale),
        Some((ViewOutcome::Unshifted, _)) | None => Ok(()),
    }
}

/// Why a frame of a print started under a camera check may not be drawn on:
/// only a frame that is not the calibration's, or whose landmarks the check's
/// reference no longer finds, or finds moved again beyond it. Its first-layer
/// verdict, whatever it is, is no reason: the check already placed the
/// projection, and a first-layer search scores a toolhead over a small part as
/// readily as the part.
fn refusal_under_check(judged: &Judged) -> Result<(), WholeFrameReason> {
    if let Some(reason) = &judged.mismatch {
        return Err(WholeFrameReason::FrameMismatch(reason.clone()));
    }
    let said = |reason: &Option<String>| reason.clone().unwrap_or_default();
    match &judged.view {
        Some((ViewOutcome::LandmarksNotFound, reason)) => {
            Err(WholeFrameReason::LandmarksNotFound(said(reason)))
        }
        Some((ViewOutcome::ViewRefitRejected, reason)) => {
            Err(WholeFrameReason::ViewRefitRejected(said(reason)))
        }
        Some((ViewOutcome::FrameMismatch, reason)) => {
            Err(WholeFrameReason::FrameMismatch(said(reason)))
        }
        Some((ViewOutcome::Refit | ViewOutcome::Unshifted, _)) | None => Ok(()),
    }
}

/// What one judged frame's landmarks say of the camera: in place where they
/// stand within tolerance of the calibration, or of the camera check the print
/// started under; moved where they stand beyond it, or beyond the correction
/// in force; and nothing where too few were found, or the frame is not the
/// calibration's, to tell.
fn camera_view_of(judged: &Judged) -> Option<CameraView> {
    if judged.rejected.is_some() {
        return Some(CameraView::Moved);
    }
    match judged.view.as_ref()?.0 {
        ViewOutcome::Unshifted => Some(CameraView::InPlace),
        ViewOutcome::Refit if judged.camera_check.is_some() => Some(CameraView::InPlace),
        ViewOutcome::Refit | ViewOutcome::ViewRefitRejected => Some(CameraView::Moved),
        ViewOutcome::LandmarksNotFound | ViewOutcome::FrameMismatch => None,
    }
}

/// One judged frame whose image is chosen.
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    /// Where the stored frame is.
    pub frame: &'a Path,
    /// When it was captured.
    pub captured_at: Timestamp,
    /// What the image is for.
    pub made_for: ImageUse,
    /// Where the print stood in its plan.
    pub plan: Option<&'a PlanPosition>,
    /// Whether the printer reported the print paused.
    pub paused: bool,
    /// How far below the plan's height the printer reported its bed, when it
    /// is lowered.
    pub bed_lowered_mm: Option<f64>,
}

/// Every check's image, the three-panel one where it can be trusted and the
/// whole frame otherwise, each with the line saying which and why.
pub struct PanelImages {
    /// The whole frames, and where every image is written.
    whole: WholeFrames,
    /// Each print's alignment verdict and last check, and the calibration.
    alignments: Arc<Alignments>,
    /// The configured camera's snapshot address: the stream every frame of a
    /// print is of, an alert's included, which the camera's own feed relays.
    camera_snapshot_url: Option<String>,
}

impl core::fmt::Debug for PanelImages {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("PanelImages")
            .field("whole", &self.whole)
            .field("camera_snapshot_url", &self.camera_snapshot_url)
            .finish_non_exhaustive()
    }
}

impl PanelImages {
    /// The images of one state directory's frames.
    #[must_use]
    pub fn new(
        state_dir: &Path,
        alignments: Arc<Alignments>,
        camera_snapshot_url: Option<String>,
    ) -> Self {
        Self {
            whole: WholeFrames::under(state_dir),
            alignments,
            camera_snapshot_url,
        }
    }

    /// The camera calibration in force, when one is configured.
    #[must_use]
    pub fn calibration(&self) -> Option<&CameraCalibration> {
        self.alignments.calibration()
    }

    /// Write the frame a camera check drew its fit on beside every check
    /// image, named for the check, and answer where it is.
    ///
    /// # Errors
    ///
    /// Why it could not be written.
    pub fn write_camera_check_image(
        &self,
        camera_check: printobserver_core::CameraCheckId,
        jpeg: &[u8],
    ) -> Result<PathBuf, String> {
        let destination = self
            .whole
            .directory
            .join(format!("camera-check-{camera_check}.jpg"));
        write_image(&self.whole.directory, &destination, jpeg)?;
        Ok(destination)
    }

    /// One print's first-layer alignment as it stands.
    #[must_use]
    pub fn alignment(&self, print_id: PrintId) -> PrintAlignment {
        self.alignments.print_alignment(print_id)
    }

    /// The image one print's last check was shown; nothing before its first.
    #[must_use]
    pub fn last_check_image(&self, print_id: PrintId) -> Option<LastCheckImage> {
        self.alignments.last_check_image(print_id)
    }

    /// The whole frame, with the line saying why.
    fn whole_frame(&self, frame: &Path, reason: &WholeFrameReason) -> Result<ShownImage, String> {
        Ok(ShownImage {
            fallback: Some(ImageFallback {
                code: reason.code(),
                message: reason.to_string(),
            }),
            ..ShownImage::plain(
                self.whole.check_image(None, frame)?,
                Some(whole_frame_note(reason)),
            )
        })
    }

    /// The image of a frame no print is named for — a look at the printer,
    /// before, between or after prints, a start's bed check among them: the
    /// whole frame over a close-up of the sheet's edges and clips
    /// ([`sheet_edges`]), with the line saying so; or, where no sheet is
    /// located in the frame, the whole frame alone, its line saying why there
    /// is no close-up. Either way the reason it is the whole frame is
    /// [`WholeFrameReason::NoPrint`].
    ///
    /// The sheet is located through the configured calibration only for the
    /// camera's own frame, which alone its calibration can fit.
    fn printer_look(&self, frame: &Path, own_camera: bool) -> Result<ShownImage, String> {
        let reason = WholeFrameReason::NoPrint;
        let written = [true, false]
            .into_iter()
            .map(|dimmed| (self.whole.sheet_edges_destination(frame, dimmed), dimmed))
            .find(|(destination, _)| destination.is_file());
        let (destination, dimmed) = if let Some(written) = written {
            written
        } else {
            let bytes = std::fs::read(frame)
                .map_err(|error| format!("{} is unreadable: {error}", frame.display()))?;
            let calibration = if own_camera {
                self.alignments
                    .calibration()
                    .zip(self.camera_snapshot_url.as_deref())
            } else {
                None
            };
            let made = sheet_edges(&SheetEdgesInputs {
                frame_jpeg: &bytes,
                calibration,
            });
            match made {
                Ok(Some(edges)) => {
                    let destination = self
                        .whole
                        .sheet_edges_destination(frame, edges.outline_whole);
                    write_image(&self.whole.directory, &destination, &edges.jpeg)?;
                    (destination, edges.outline_whole)
                }
                Ok(None) => {
                    let mut shown = self.whole_frame(frame, &reason)?;
                    shown.note = shown.note.map(|note| format!("{note}{NO_SHEET_CLAUSE}"));
                    return Ok(shown);
                }
                // The frame was judged whole by the vision port before it was
                // stored, so neither refusal is reached by a frame the camera
                // gave; one that is is shown as any image that cannot be made.
                Err(error) => return Err(error.to_string()),
            }
        };
        Ok(ShownImage {
            fallback: Some(ImageFallback {
                code: reason.code(),
                message: reason.to_string(),
            }),
            ..ShownImage::plain(destination, Some(sheet_edges_note(&reason, dimmed)))
        })
    }

    /// Keep the camera check a print started under, from its record, so its
    /// checks are drawn through it from now on.
    pub fn adopt_camera_check(
        &self,
        print_id: PrintId,
        record: Option<&printobserver_types::EventRecord>,
    ) {
        if let Some(record) = record {
            self.alignments.adopt_camera_check(print_id, record);
        }
    }

    /// Judge one frame of a print — its view, and its first-layer alignment
    /// as `alignment` asks — keeping what that decides. Nothing when no
    /// calibration or no camera stream is configured, which leaves nothing to
    /// judge a frame against.
    #[must_use]
    pub fn judge_frame(
        &self,
        print_id: PrintId,
        frame: &[u8],
        frame_sha256: &str,
        plan: Option<&PlanPosition>,
        alignment: AlignmentJudging,
    ) -> Option<Judged> {
        self.alignments.calibration()?;
        let url = self.camera_snapshot_url.as_deref()?;
        Some(self.alignments.judge(
            print_id,
            &Judging {
                frame_jpeg: frame,
                frame_sha256,
                camera_snapshot_url: url,
                plan,
                alignment,
            },
        ))
    }

    /// The image one frame of a print is shown once it has been judged: the
    /// three-panel image where the judgement allows it, and the whole frame
    /// with the reason otherwise.
    ///
    /// # Errors
    ///
    /// Why no image could be made at all: the frame unreadable, or the image
    /// unwritable.
    pub fn image_of(
        &self,
        print_id: PrintId,
        shown: &Shown<'_>,
        judged: Option<&Judged>,
    ) -> Result<ShownImage, String> {
        let previous = self.alignments.previous_check(print_id);
        match self.chosen(print_id, shown, judged, previous.as_ref())? {
            Ok(composite) => Ok(composite),
            Err(reason) => self.whole_frame(shown.frame, &reason),
        }
    }

    /// The three-panel image of one judged frame of a print, or why it is
    /// shown the whole frame instead.
    fn chosen(
        &self,
        print_id: PrintId,
        shown: &Shown<'_>,
        judged: Option<&Judged>,
        previous: Option<&PreviousCheck>,
    ) -> Result<Result<ShownImage, WholeFrameReason>, String> {
        let Some(calibration) = self.alignments.calibration() else {
            return Ok(Err(WholeFrameReason::NoCalibration));
        };
        let Some(url) = self.camera_snapshot_url.as_deref() else {
            return Ok(Err(WholeFrameReason::NoStream));
        };
        if let Some(lowered_mm) = shown.bed_lowered_mm {
            return Ok(Err(WholeFrameReason::BedLowered(lowered_mm)));
        }
        if shown.paused {
            return Ok(Err(WholeFrameReason::Paused));
        }
        let Some(judged) = judged else {
            return Ok(Err(WholeFrameReason::AlignmentPending));
        };
        if let Some(detail) = &judged.unreadable {
            return Err(detail.clone());
        }
        let Some(plan) = shown.plan else {
            return Ok(Err(WholeFrameReason::NoPosition));
        };
        let at = PlanAt {
            index: &plan.index,
            file_position_bytes: plan.file_position_bytes,
        };
        if at.index.object_at(at.file_position_bytes).is_none()
            || at.index.object_outlines().is_empty()
        {
            return Ok(Err(WholeFrameReason::NoObject));
        }
        if at.index.layer_at(at.file_position_bytes).is_none() {
            return Ok(Err(WholeFrameReason::NoLayer));
        }
        if let Err(reason) = refusal_of(judged) {
            return Ok(Err(reason));
        }
        let pieces = match pieces_clause(at.index) {
            Ok(pieces) => pieces,
            Err(reason) => return Ok(Err(reason)),
        };
        let current = std::fs::read(shown.frame)
            .map_err(|error| format!("{} is unreadable: {error}", shown.frame.display()))?;
        // A previous frame gone from the store, or one that no longer decodes,
        // is one the panel cannot show, which leaves panel 3 empty rather than
        // the check without an image.
        let earlier = previous
            .and_then(|check| earlier_frame(&check.frame).map(|bytes| (bytes, check.captured_at)));
        let composed = match compose_at(
            at,
            (&current, shown.captured_at),
            earlier.as_ref().map(|(bytes, at)| (bytes.as_slice(), *at)),
            url,
            calibration,
            judged.correction.as_ref(),
        ) {
            Ok(composed) => composed,
            // The current frame was judged whole by the vision port before it
            // was stored, and the previous one was decoded above, so neither
            // refusal is reached by a frame the camera gave; one that is is a
            // check shown the stored frame, as any check image that cannot be
            // made is, which `a check image that cannot be written` proves.
            Err(WholeFrameReason::Refused(
                ComposeError::Undecodable { detail } | ComposeError::Encode { detail },
            )) => return Err(detail),
            Err(reason) => return Ok(Err(reason)),
        };
        let destination = self.composite_destination(shown.frame, previous);
        write_image(&self.whole.directory, &destination, &composed.jpeg)?;
        let mut note = composite_note(
            shown.made_for,
            shown.captured_at,
            earlier.as_ref().map(|(_, at)| *at),
            composed.hidden_percent,
        );
        note.push_str(&panel_one_clause(&composed.text));
        note.push_str(&pieces);
        // Both are measured on every check, each said on the log; a part
        // off its place is what is handed when both speak, being the more
        // urgent and the one a growth measurement over an emptied place
        // follows from.
        let measured = if shown.made_for == ImageUse::Check {
            let moved = moved_measured(print_id, &composed, previous);
            let grown = self.growth_measured(print_id, plan, &current, url, calibration);
            match (moved, grown) {
                (Some(against), otherwise) => Measured::Moved(MovedAgainst {
                    otherwise,
                    ..against
                }),
                (None, Some(finding)) => Measured::Found(finding),
                (None, None) => Measured::Nothing,
            }
        } else {
            Measured::Nothing
        };
        Ok(Ok(ShownImage {
            composite: true,
            earlier_captured_at: earlier.as_ref().map(|(_, at)| *at),
            measured,
            ..ShownImage::plain(destination, Some(note))
        }))
    }

    /// Measure a second frame of a print against the same earlier frame its
    /// first was: the measurement, or why it could not be made, and what was
    /// judged of the frame.
    ///
    /// The frame is judged and drawn as a look's is, through the print's
    /// correction, so what refuses a check its three-panel image refuses it a
    /// measurement.
    fn place_of_second(
        &self,
        print_id: PrintId,
        against: &MovedAgainst,
        second: &SecondFrame,
    ) -> (Result<Place, String>, Vec<EventBody>) {
        let (Some(calibration), Some(url)) = (
            self.alignments.calibration(),
            self.camera_snapshot_url.as_deref(),
        ) else {
            return (
                Err("no camera calibration is configured".to_owned()),
                Vec::new(),
            );
        };
        let Ok(current) = std::fs::read(&second.frame) else {
            return (
                Err("the second frame could not be read".to_owned()),
                Vec::new(),
            );
        };
        let Some(judged) = self.judge_frame(
            print_id,
            &current,
            &second.frame_sha256,
            Some(&second.plan),
            AlignmentJudging::Never,
        ) else {
            return (
                Err("the second frame could not be judged".to_owned()),
                Vec::new(),
            );
        };
        let measured = refusal_of(&judged)
            .map_err(|reason| reason.to_string())
            .and_then(|()| {
                earlier_frame(&against.earlier)
                    .ok_or_else(|| "the earlier check's frame is gone".to_owned())
            })
            .and_then(|earlier| {
                compose_at(
                    PlanAt {
                        index: &second.plan.index,
                        file_position_bytes: second.plan.file_position_bytes,
                    },
                    (&current, second.captured_at),
                    Some((&earlier, against.earlier_at)),
                    url,
                    calibration,
                    judged.correction.as_ref(),
                )
                .map_err(|reason| reason.to_string())
            })
            .and_then(|composed| {
                composed
                    .place
                    .filter(Place::enough)
                    .ok_or_else(|| "it shows too little of the part's place".to_owned())
            });
        (measured, judged.records)
    }

    /// Whether the parts grew: the [`not_grown_finding`] when the measurement
    /// against the newest earlier
    /// check's frame at least [`MIN_RISE_MM`] below finds they did not, and
    /// nothing otherwise — no such frame, one gone from the store, a layer
    /// laying supports alone, or a measurement that found growth or could not
    /// tell. Each measurement made is said on the log.
    fn growth_measured(
        &self,
        print_id: PrintId,
        plan: &PlanPosition,
        current: &[u8],
        url: &str,
        calibration: &CameraCalibration,
    ) -> Option<MeasuredFinding> {
        let layer = plan.index.layer_at(plan.file_position_bytes)?;
        let print_z_mm = plan.index.layer_z_mm(layer)?;
        let reference = self
            .alignments
            .growth_reference(print_id, print_z_mm, MIN_RISE_MM)?;
        let earlier = std::fs::read(&reference.frame).ok()?;
        let toolpath = plan.index.layer_toolpath(layer).ok()?;
        let measured = measure_growth(&GrowthInputs {
            earlier_jpeg: &earlier,
            earlier_print_z_mm: reference.print_z_mm,
            current_jpeg: current,
            current_print_z_mm: print_z_mm,
            camera_snapshot_url: url,
            toolpath: &toolpath,
            calibration,
        })
        .ok()??;
        let not_grown = measured.not_grown();
        eprintln!(
            "printobserver: print {print_id}: growth from Z {:.1} ({}) to Z {print_z_mm:.1}: carried {:.2}, held {:.2}, {:.0}% carried over {} samples {:.1} px apart: {}",
            reference.print_z_mm,
            reference.captured_at,
            measured.carried,
            measured.held,
            measured.carried_share * 100.0,
            measured.samples,
            measured.separation_px,
            if not_grown { "not grown" } else { "no verdict" }
        );
        not_grown
            .then(|| not_grown_finding(reference.captured_at, print_z_mm - reference.print_z_mm))
    }

    /// Where the three-panel image of one stored frame, after one previous
    /// check, is written: named for both, which name it uniquely.
    fn composite_destination(&self, frame: &Path, previous: Option<&PreviousCheck>) -> PathBuf {
        let named = |frame: &Path| {
            let part = |part: Option<&std::ffi::OsStr>| {
                part.map_or_else(String::new, |part| part.to_string_lossy().into_owned())
            };
            format!(
                "{}-{}",
                part(frame.parent().and_then(Path::file_name)),
                part(frame.file_name())
            )
        };
        let after = previous.map_or_else(|| "first".to_owned(), |check| named(&check.frame));
        self.whole
            .directory
            .join(format!("{}-composite-after-{after}.jpg", named(frame)))
    }
}

impl CheckImages for PanelImages {
    fn check_image(&self, print_id: Option<PrintId>, frame: &Path) -> Result<PathBuf, String> {
        self.whole.check_image(print_id, frame)
    }

    fn restart_growth(&self, print_id: PrintId) {
        self.alignments.restart_growth(print_id);
    }

    fn settle_moved(
        &self,
        print_id: PrintId,
        against: &MovedAgainst,
        second: Result<&SecondFrame, &str>,
    ) -> Settled {
        let (measured, records) = match second {
            Ok(second) => self.place_of_second(print_id, against, second),
            Err(why) => (Err(why.to_owned()), Vec::new()),
        };
        let since = against.earlier_at;
        let (said, settled) = match measured {
            Ok(place) if place.moved() => (place_said(&place), Ok(moved_finding(since))),
            Ok(place) if place.in_place() => (place_said(&place), Err(READ_IN_PLACE.to_owned())),
            Ok(place) => (place_said(&place), Err(BETWEEN.to_owned())),
            Err(why) => (format!("not measured, because {why}"), Err(why)),
        };
        let outcome = match &settled {
            Ok(_) => "both say moved",
            Err(why) if why == READ_IN_PLACE => {
                "unconfirmed, the second reading as the part in place"
            }
            Err(_) => "unconfirmed",
        };
        // Parts that stopped growing are their own measurement, which no second
        // frame of the part's place is owed for.
        let finding = settled.unwrap_or_else(|why| {
            against
                .otherwise
                .clone()
                // llmlint: ignore[changed_behavior_has_e2e] suppressions.toml has the reason.
                .unwrap_or_else(|| unconfirmed_finding(since, &why))
        });
        eprintln!(
            "printobserver: print {print_id}: place against the check frame captured {since}, a second frame: {said}; the first frame: {}: {outcome}",
            against.first
        );
        Settled {
            finding: Some(finding),
            records,
        }
    }

    fn composes(&self, print_id: PrintId) -> bool {
        self.alignments.calibration().is_some()
            && self.camera_snapshot_url.is_some()
            && (self.alignments.started_under_a_camera_check(print_id)
                || matches!(
                    self.alignments.print_alignment(print_id),
                    PrintAlignment::Passed { .. }
                ))
    }

    fn shown_image(&self, request: &CheckImageRequest<'_>) -> Result<ShownImage, String> {
        let Some(print_id) = request.print_id else {
            return self.printer_look(request.frame, request.own_camera);
        };
        if let Some(record) = &request.camera_check {
            self.alignments.adopt_camera_check(print_id, record);
        }
        // A check taken while the printer reports the print paused is not
        // judged: its bed is lowered off the plan's height. One whose bed the
        // printer reports lowered while it says the print is printing — its
        // own stop — is judged for its camera's landmarks alone, which the
        // bed's height does not move, and never for its first layer.
        let lowered = request.bed_lowered_mm.is_some();
        let judged = if request.paused {
            None
        } else {
            let alignment = if request.made_for == ImageUse::Check && request.own_camera && !lowered
            {
                AlignmentJudging::WhilePending
            } else {
                AlignmentJudging::Never
            };
            match std::fs::read(request.frame) {
                Ok(current) => self.judge_frame(
                    print_id,
                    &current,
                    request.frame_sha256,
                    request.plan.as_ref(),
                    alignment,
                ),
                Err(error) => {
                    return Err(format!(
                        "{} is unreadable: {error}",
                        request.frame.display()
                    ));
                }
            }
        };
        let shown = Shown {
            frame: request.frame,
            captured_at: request.captured_at,
            made_for: request.made_for,
            plan: request.plan.as_ref(),
            paused: request.paused,
            bed_lowered_mm: request.bed_lowered_mm,
        };
        let mut image = self.image_of(print_id, &shown, judged.as_ref())?;
        image.camera_view = judged.as_ref().and_then(camera_view_of);
        image.records = judged.map(|judged| judged.records).unwrap_or_default();
        // Only the camera's own frame is a later check's panel 3 or the
        // reference its growth is measured from: a detector's picture need be
        // neither the calibration's size nor its stream, and the composer
        // refuses a previous frame of another size than the current one. A
        // frame of a lowered bed is neither: the part stands off the plan's
        // height in it.
        if request.made_for == ImageUse::Check && request.own_camera && !lowered {
            self.alignments.record_check(
                print_id,
                &PreviousCheck {
                    frame: request.frame.to_path_buf(),
                    captured_at: request.captured_at,
                },
            );
            if let Some(print_z_mm) = request.plan.as_ref().and_then(plan_z) {
                self.alignments.record_checked_frame(
                    print_id,
                    CheckedFrame {
                        frame: request.frame.to_path_buf(),
                        captured_at: request.captured_at,
                        print_z_mm,
                    },
                    MIN_RISE_MM,
                );
            }
        }
        if request.made_for == ImageUse::Check {
            image.records.extend(self.alignments.note_check_image(
                print_id,
                LastCheckImage {
                    at: request.captured_at,
                    kind: image.kind(),
                    fallback: image.fallback.clone(),
                },
                request.frame_sha256,
            ));
        }
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use printobserver_core::{CheckImages as _, MovedAgainst};
    use printobserver_types::{PrintId, Timestamp};

    /// Parts measured as stopped growing are found on the first frame alone,
    /// so a part that also read as moved, which no second frame settled, leaves
    /// that finding standing rather than the doubt.
    #[test]
    fn parts_that_stopped_growing_stand_over_an_unsettled_move() {
        let state = tempfile::TempDir::new().expect("a state directory");
        let store =
            printobserver_store_sqlite::MemoryStore::new(state.path()).expect("an in-memory store");
        let alignments =
            crate::alignment::Alignments::new(state.path(), None, std::sync::Arc::new(store))
                .expect("the verdicts' directories");
        let images = super::PanelImages::new(state.path(), std::sync::Arc::new(alignments), None);
        let since = Timestamp::from_unix_seconds(1_791_489_600).expect("a time");
        let against = |otherwise| MovedAgainst {
            earlier: state.path().join("earlier.jpg"),
            earlier_at: since,
            first: "160 of 400 samples".to_owned(),
            moves_on: 1,
            otherwise,
        };
        let why = "the camera answered nothing";
        let stopped = super::not_grown_finding(since, 1.0);

        let both = images.settle_moved(PrintId::new(), &against(Some(stopped.clone())), Err(why));
        assert_eq!(both.finding, Some(stopped));

        let moved_alone = images.settle_moved(PrintId::new(), &against(None), Err(why));
        assert_eq!(
            moved_alone.finding,
            Some(super::unconfirmed_finding(since, why))
        );
    }
}
