//! The camera check over the 2026-11-28 empty-sheet frames, judged through the
//! calibration fitted the day before, the camera unmoved since.
//!
//! Moved copies of these frames, and frames that cannot show whether the camera
//! moved, are the command-line journey's (`crates/printobserver/tests/journeys/
//! camera_checking.rs`), which drives the same fit through the server.

use printobserver_panels::{
    CameraCalibration, SheetFit, SheetInputs, SheetOutline, SheetVerdict, UnjudgeableCause,
    ViewModel, fit_sheet,
};

use crate::support::{frame, recorded_z, root};

/// The calibration the frames were taken under.
fn calibration() -> CameraCalibration {
    CameraCalibration::from_json(
        &std::fs::read(root().join("tests/real-prints/cameras/core-one-2026-11-27.json"))
            .expect("the committed calibration is there"),
    )
    .expect("the committed calibration is valid")
}

/// One frame fitted against one sheet at one bed height.
fn fitted(calibration: &CameraCalibration, sheet: &str, jpeg: &[u8], bed_z_mm: f64) -> SheetFit {
    fit_sheet(&SheetInputs {
        frame_jpeg: jpeg,
        camera_snapshot_url: &calibration.camera_snapshot_url,
        calibration,
        sheet: SheetOutline::committed(sheet).expect("a committed sheet"),
        bed_z_mm,
    })
    .expect("a frame of the calibration's size and stream is judged")
}

/// Every empty frame as captured, on both sheets, at every height from 2 to
/// 150 mm, is aligned: the translation within the tolerance, the residual
/// within its limit, and a correction whose reference is every landmark found.
#[test]
fn every_empty_sheet_frame_as_captured_is_aligned() {
    let calibration = calibration();
    for sheet in ["smooth-pei", "textured-pei"] {
        for z in [2, 15, 30, 45, 60, 100, 150] {
            let file = format!("{sheet}-z{z:03}.jpg");
            let bed_z_mm = recorded_z("empty-sheets", &file);
            let fit = fitted(&calibration, sheet, &frame("empty-sheets", &file), bed_z_mm);
            assert_eq!(fit.verdict, SheetVerdict::Aligned, "{file}: {fit:?}");
            let offset = fit.offset_px().expect("an offset");
            assert!(offset <= 10.0, "{file}: {offset}");
            assert!(
                fit.residual_px.is_some_and(|residual| residual <= 5.0),
                "{file}"
            );
            let correction = fit
                .correction
                .as_ref()
                .expect("an aligned frame's correction");
            assert_eq!(correction.model, ViewModel::Translation);
            assert_eq!(correction.landmarks.len(), 4, "{file}");
            let [dx, dy] = correction.shift_px();
            assert!(((dx.hypot(dy)) - offset).abs() < 1e-9, "{file}");
            assert_eq!(fit.landmarks_moved, 0, "{file}");
            assert!(image::load_from_memory(&fit.drawn_jpeg).is_ok(), "{file}");
        }
    }
}

/// The print's three judged frames, the head over the part on each, are
/// aligned at their own heights: a head over the bed is no reason to judge
/// nothing while three edges and two landmarks stay in view.
#[test]
fn the_prints_frames_with_the_head_over_the_part_are_aligned() {
    let calibration = calibration();
    let case = "two-colour-box-2026-11-28";
    for file in [
        "070026-94b6cef20a02.jpg",
        "070721-f07bf91246a3.jpg",
        "070922-de189020b6f6.jpg",
    ] {
        let fit = fitted(
            &calibration,
            "smooth-pei",
            &frame(case, file),
            recorded_z(case, file),
        );
        assert_eq!(fit.verdict, SheetVerdict::Aligned, "{file}: {fit:?}");
    }
}

/// A black frame finds no sheet and no landmark, so it cannot show whether
/// the camera moved, and carries no correction.
#[test]
fn a_black_frame_finds_no_sheet() {
    let calibration = calibration();
    let [w, h] = calibration.image_size_px;
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&image::RgbImage::new(w, h))
        .expect("a black frame encodes");
    let fit = fitted(&calibration, "textured-pei", &jpeg, 30.0);
    assert_eq!(
        fit.verdict,
        SheetVerdict::Unjudgeable(UnjudgeableCause::NoSheetFound)
    );
    assert_eq!((fit.landmarks_visible, fit.shift_px), (0, None));
    assert!(fit.correction.is_none());
}
