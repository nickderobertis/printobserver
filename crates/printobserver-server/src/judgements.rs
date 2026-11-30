//! The records of what the server judged of a print's camera frames.
//!
//! Every judgement of a print's first-layer alignment and of its camera's view
//! is written into the print's history, each naming by its SHA-256 the stored
//! frame it was made on ([`printobserver_core::ImageRef::sha256`]), so a
//! reader can open the very frame behind any verdict. Two further kinds are
//! change notices rather than judgements: the correction a pass put in force
//! while the landmarks had moved ([`CameraViewRefitPayload`]), and each change
//! in which image a print's checks are shown, with its reason
//! ([`CheckImageChangedPayload`]).
//!
//! This crate alone writes these kinds, so it declares them, as it declares the
//! startup reconciliation.

use printobserver_panels::{ViewCorrection, ViewJudgement, ViewOutcome};
use printobserver_supervisor_api::{ImageFallback, ImageKind};
use printobserver_types::EventPayload;
use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Deserializer, Serialize};

/// The version of the `camera_view_judged` record this server writes.
///
/// Version 1 carried the frame, its outcome, its reason and the correction in
/// force, and stated no version: a record with none is a version-1 record.
/// Version 2 added `landmarks` and `residual_px`, what the judgement measured
/// on its own frame, so a reader can tell a record that measured nothing it
/// could write from one written before there was anywhere to write it.
pub const CAMERA_VIEW_JUDGED_SCHEMA_VERSION: u32 = 2;

/// The version a `camera_view_judged` record stating none is at.
const fn camera_view_judged_first_version() -> u32 {
    1
}

/// A `camera_view_judged` record's version, refusing one this server does not
/// know: a later one is written by a later release, whose fields this reading
/// would silently lose.
fn known_camera_view_judged_version<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    let version = u32::deserialize(deserializer)?;
    if (1..=CAMERA_VIEW_JUDGED_SCHEMA_VERSION).contains(&version) {
        Ok(version)
    } else {
        Err(printobserver_types::serde::de::Error::custom(format!(
            "schema_version is {version}, and this program reads camera_view_judged versions 1 to {CAMERA_VIEW_JUDGED_SCHEMA_VERSION}"
        )))
    }
}

/// What one judgement of a print's first layer came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum AlignmentJudgedVerdict {
    /// The first layer is clearly found, and its offset is the print's
    /// correction from now on.
    Passed,
    /// The frame could not tell; a later check's frame is judged again.
    Inconclusive,
    /// The camera's frames cannot be judged against the calibration, which
    /// holds for the rest of the print.
    Failed,
}

/// One judgement of a print's first-layer alignment, on one frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct FirstLayerAlignmentJudgedPayload {
    /// What it came to.
    pub verdict: AlignmentJudgedVerdict,
    /// How far the printed first layer was found from its uncorrected
    /// projection, in calibration pixels; null when it was not searched for.
    pub offset_px: Option<f64>,
    /// The correction the pass put in force, `[dx, dy]` pixels; null unless it
    /// passed.
    pub correction_px: Option<[f64; 2]>,
    /// The peak smoothed contrast the layer was found at, in grey levels; null
    /// when it was not searched for.
    pub match_strength: Option<f64>,
    /// `clearly_found` for a pass, `covered` or `not_clearly_found` for an
    /// inconclusive judgement, and the failure's own sentence for a failure.
    pub reason: String,
    /// The stored frame it was judged on.
    pub frame_sha256: String,
    /// The correction in force when the frame was judged; null before the
    /// print's first pass.
    pub view_correction: Option<ViewCorrection>,
}

impl EventPayload for FirstLayerAlignmentJudgedPayload {
    const KIND: &'static str = "first_layer_alignment_judged";
}

/// One judgement of a print's camera view, on one frame: one for every
/// judgement, whatever it found and whether or not it repeats the last.
///
/// `view_correction` is what the frame was judged *against*, so it repeats
/// from check to check for as long as one correction stays in force;
/// `landmarks` and `residual_px` are what was measured on *this* frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct CameraViewJudgedPayload {
    /// The version of this record: the schema's maximum for every record
    /// this server writes, and 1 for a record stating none, which was written
    /// before `landmarks` and `residual_px` existed.
    #[serde(
        default = "camera_view_judged_first_version",
        deserialize_with = "known_camera_view_judged_version"
    )]
    #[schemars(range(min = 1, max = CAMERA_VIEW_JUDGED_SCHEMA_VERSION))]
    pub schema_version: u32,
    /// The stored frame it was judged on.
    pub frame_sha256: String,
    /// What it found.
    pub outcome: ViewOutcome,
    /// The correction in force when the frame was judged; null when none was.
    /// Its landmarks are the reference this frame was compared against, found
    /// on the frame the correction was taken on rather than on this one.
    pub view_correction: Option<ViewCorrection>,
    /// Why the frame may not be drawn on: for the three refusals, and for a
    /// refit view, whose camera has moved since its calibration; null for an
    /// unshifted one.
    pub reason: Option<String>,
    /// Every landmark of the calibration as this frame showed it, in the
    /// calibration's order; absent when the frame could not be searched, as
    /// one of another size or stream cannot.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub landmarks: Vec<JudgedLandmark>,
    /// The RMS distance, over this frame's visible landmarks, between where
    /// it showed them and where the judgement expected them: the correction
    /// in force's reference, over the landmarks it names, or each landmark's
    /// calibrated place when none is in force. Absent when no landmark it
    /// compared was visible.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub residual_px: Option<f64>,
}

/// One landmark of the calibration as one judged frame showed it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct JudgedLandmark {
    /// The calibration's name for it.
    pub name: String,
    /// How far from its calibrated place this frame showed it, `[dx, dy]`
    /// pixels.
    pub offset_px: [f64; 2],
    /// The correlation it was found at.
    pub score: f64,
    /// Whether it was found at all, rather than hidden by the head, the
    /// gantry or a part; a hidden landmark's offset is where its search
    /// scored best, and counts for nothing.
    pub visible: bool,
    /// How far it lies from where the correction in force's reference had it,
    /// in pixels; absent when no correction is in force or its reference does
    /// not name this landmark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_reference_px: Option<f64>,
}

impl CameraViewJudgedPayload {
    /// The record of one view judgement of the frame `frame_sha256`: what it
    /// found, and every landmark the judgement measured on that frame,
    /// against the correction in force.
    #[must_use]
    pub fn of(
        frame_sha256: &str,
        view: &ViewJudgement,
        view_correction: Option<ViewCorrection>,
        reason: Option<String>,
    ) -> Self {
        let landmarks: Vec<JudgedLandmark> = view
            .landmarks
            .iter()
            .map(|found| JudgedLandmark {
                name: found.name.clone(),
                offset_px: found.located.offset_px,
                score: f64::from(found.located.score),
                visible: found.visible(),
                from_reference_px: view_correction.as_ref().and_then(|correction| {
                    correction
                        .landmarks
                        .iter()
                        .find(|reference| reference.name == found.name)
                        .map(|reference| {
                            (found.located.offset_px[0] - reference.offset_px[0])
                                .hypot(found.located.offset_px[1] - reference.offset_px[1])
                        })
                }),
            })
            .collect();
        let compared: Vec<f64> = landmarks
            .iter()
            .filter(|landmark| landmark.visible)
            .filter_map(|landmark| match view_correction {
                Some(_) => landmark.from_reference_px,
                None => Some(landmark.offset_px[0].hypot(landmark.offset_px[1])),
            })
            .collect();
        let residual_px = (!compared.is_empty()).then(|| {
            let count = f64::from(u32::try_from(compared.len()).unwrap_or(u32::MAX));
            (compared
                .iter()
                .map(|distance| distance * distance)
                .sum::<f64>()
                / count)
                .sqrt()
        });
        Self {
            schema_version: CAMERA_VIEW_JUDGED_SCHEMA_VERSION,
            frame_sha256: frame_sha256.to_owned(),
            outcome: view.outcome,
            view_correction,
            reason,
            landmarks,
            residual_px,
        }
    }
}

impl EventPayload for CameraViewJudgedPayload {
    const KIND: &'static str = "camera_view_judged";
}

/// A first-layer pass put a correction in force while the landmarks had moved
/// from the calibration: the print's first, or one taken again after the
/// camera moved again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct CameraViewRefitPayload {
    /// The stored frame the correction was taken on.
    pub frame_sha256: String,
    /// The correction now in force.
    pub view_correction: ViewCorrection,
}

impl EventPayload for CameraViewRefitPayload {
    const KIND: &'static str = "camera_view_refit";
}

/// The image a print's checks are shown changed: its first check's image, and
/// every check whose image kind or fallback code differs from the last one
/// recorded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct CheckImageChangedPayload {
    /// Which image the check was shown.
    pub kind: ImageKind,
    /// Why it was the whole frame; null for the three-panel image.
    pub fallback: Option<ImageFallback>,
    /// The stored frame the check's image was made of.
    pub frame_sha256: String,
}

impl EventPayload for CheckImageChangedPayload {
    const KIND: &'static str = "check_image_changed";
}

/// A frame's SHA-256, as samples name one.
const SAMPLE_SHA256: &str = "9f2c4d1e8b7a6f5e4d3c2b1a0f9e8d7c6b5a4f3e2d1c0b9a8f7e6d5c4b3a2f1e";

/// The correction samples carry.
fn sample_correction() -> ViewCorrection {
    ViewCorrection::translation(
        [14.0, 4.0],
        vec![
            printobserver_panels::ReferenceLandmark {
                name: "frame-screws-right-front".to_owned(),
                offset_px: [59.1, 0.7],
                score: 0.83,
            },
            printobserver_panels::ReferenceLandmark {
                name: "frame-label-right".to_owned(),
                offset_px: [79.6, 0.2],
                score: 0.84,
            },
        ],
    )
}

impl Sample for FirstLayerAlignmentJudgedPayload {
    fn sample_full() -> Self {
        Self {
            verdict: AlignmentJudgedVerdict::Passed,
            offset_px: Some(14.6),
            correction_px: Some([14.0, 4.0]),
            match_strength: Some(57.6),
            reason: "clearly_found".to_owned(),
            frame_sha256: SAMPLE_SHA256.to_owned(),
            view_correction: Some(sample_correction()),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            verdict: AlignmentJudgedVerdict::Inconclusive,
            offset_px: None,
            correction_px: None,
            match_strength: None,
            reason: "not_clearly_found".to_owned(),
            frame_sha256: SAMPLE_SHA256.to_owned(),
            view_correction: None,
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            verdict: AlignmentJudgedVerdict::Failed,
            reason: "the camera is not the stream the calibration was fitted on".to_owned(),
            ..Self::sample_minimal()
        }]
    }
}

impl Sample for CameraViewJudgedPayload {
    fn sample_full() -> Self {
        Self {
            schema_version: CAMERA_VIEW_JUDGED_SCHEMA_VERSION,
            frame_sha256: SAMPLE_SHA256.to_owned(),
            outcome: ViewOutcome::ViewRefitRejected,
            view_correction: Some(sample_correction()),
            reason: Some(
                "the camera has moved again since this print's first-layer correction was taken: frame-label-right is 10.2 px from where that correction's frame had it"
                    .to_owned(),
            ),
            landmarks: vec![
                JudgedLandmark {
                    name: "frame-screws-right-front".to_owned(),
                    offset_px: [68.4, 1.1],
                    score: 0.81,
                    visible: true,
                    from_reference_px: Some(9.3),
                },
                JudgedLandmark {
                    name: "frame-label-right".to_owned(),
                    offset_px: [89.8, 0.4],
                    score: 0.79,
                    visible: true,
                    from_reference_px: Some(10.2),
                },
                JudgedLandmark {
                    name: "chassis-corner-top-right".to_owned(),
                    offset_px: [12.0, -40.5],
                    score: 0.31,
                    visible: false,
                    from_reference_px: None,
                },
            ],
            residual_px: Some(9.76),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            schema_version: CAMERA_VIEW_JUDGED_SCHEMA_VERSION,
            frame_sha256: SAMPLE_SHA256.to_owned(),
            outcome: ViewOutcome::Unshifted,
            view_correction: None,
            reason: None,
            landmarks: Vec::new(),
            residual_px: None,
        }
    }

    fn sample_alternates() -> Vec<Self> {
        [
            ViewOutcome::Refit,
            ViewOutcome::LandmarksNotFound,
            ViewOutcome::FrameMismatch,
        ]
        .into_iter()
        .map(|outcome| Self {
            outcome,
            ..Self::sample_minimal()
        })
        .collect()
    }
}

impl Sample for CameraViewRefitPayload {
    fn sample_full() -> Self {
        Self {
            frame_sha256: SAMPLE_SHA256.to_owned(),
            view_correction: sample_correction(),
        }
    }
}

impl Sample for CheckImageChangedPayload {
    fn sample_full() -> Self {
        Self {
            kind: ImageKind::WholeFrame,
            fallback: Some(ImageFallback::sample_full()),
            frame_sha256: SAMPLE_SHA256.to_owned(),
        }
    }

    fn sample_minimal() -> Self {
        Self {
            kind: ImageKind::ThreePanel,
            fallback: None,
            frame_sha256: SAMPLE_SHA256.to_owned(),
        }
    }
}
