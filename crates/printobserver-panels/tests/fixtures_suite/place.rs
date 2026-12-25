//! The place measurement over recorded real-print frames.
//!
//! Every recorded frame the fixtures place in a print's plan is composed as
//! a check, against the recorded frame of the same print before it as the
//! previous check's. The jar top that came loose at about Z 10 mm and was
//! pushed right under the head is measured moved at its first frame showing
//! it, against either earlier frame; so is the jar top that came off the
//! sheet on its first layers. No frame of a print whose part stayed in place
//! is — a head across the part, supports, first layers, a planned colour
//! change and parts that stopped growing in place included. A loose part the
//! head dragged partly back over its place and a part in place under the head
//! read alike, and neither is measured moved or in place. What spares a sample
//! whose colour has not changed is held by how far apart it leaves the two: the
//! lowest share of a part that came loose, and the highest of one in place.
//! Every assertion states what was measured.

use printobserver_panels::occlusion::QUEUED_MOVES;
use printobserver_panels::place::MIN_SAMPLES;
use printobserver_panels::{
    CameraCalibration, CheckImageInputs, Place, ViewCorrection, compose_check_image,
};
use printobserver_types::Timestamp;

use crate::support::{calibration_of, frame, index, recorded_position_if_any};

/// A part that came loose, each frame showing it moved after the earlier
/// frame the measurement holds it against.
const MOVED: [(&str, &str, &str); 3] = [
    (
        "jar-top-wrong-material-detach-spaghetti",
        "agent-024-look-193624.jpg",
        "agent-026-obs-193913-p40.2.jpg",
    ),
    (
        "jar-top-wrong-material-detach-spaghetti",
        "agent-020-obs-193110-p34.3.jpg",
        "agent-026-obs-193913-p40.2.jpg",
    ),
    (
        "jar-top-wrong-material-first-layer-detach",
        "agent-008-look-182419.jpg",
        "agent-009-obs-182450-p03.1.jpg",
    ),
];

/// Every recorded print whose part stayed in place over the frames given,
/// those frames in capture order.
const IN_PLACE: [(&str, &[&str]); 8] = [
    (
        "jar-top-wrong-material-first-layer-detach",
        &[
            "agent-001-obs-181445-p00.0.jpg",
            "agent-007-obs-182248-p00.3.jpg",
        ],
    ),
    (
        "jar-top-wrong-material-detach-spaghetti",
        &[
            "agent-006-obs-191658-p04.3.jpg",
            "agent-020-obs-193110-p34.3.jpg",
            "agent-024-look-193624.jpg",
        ],
    ),
    (
        "jar-top-petg-healthy",
        &[
            "agent-007-obs-121230-p01.3.jpg",
            "agent-018-obs-123246-p24.5.jpg",
            "agent-027-obs-124858-p38.9.jpg",
            "agent-028-obs-125100-p39.7.jpg",
            "agent-029-obs-125301-p40.8.jpg",
            "agent-031-obs-125703-p43.2.jpg",
            "agent-049-obs-133131-p59.0.jpg",
            "agent-059-obs-135146-p74.2.jpg",
            "agent-069-obs-141200-p88.4.jpg",
        ],
    ),
    (
        "bubbler-guard-and-pad-pla-healthy",
        &[
            "agent-001-obs-164721-p00.0.jpg",
            "agent-003-obs-165123-p00.1.jpg",
            "agent-005-obs-165325-p01.7.jpg",
            "agent-016-obs-170731-p13.8.jpg",
            "agent-048-obs-180412-p65.7.jpg",
            "agent-067-obs-184042-p89.2.jpg",
            "agent-086-obs-191910-p98.6.jpg",
        ],
    ),
    (
        "petg-spool-jam-air-print",
        &["frame-144430-p01.4.jpg", "frame-162654-p09.8.jpg"],
    ),
    (
        "two-colour-planned-change",
        &[
            "131006-periodic_observation.jpg",
            "131207-periodic_observation.jpg",
            "131408-periodic_observation.jpg",
            "131609-periodic_observation.jpg",
            "133618-periodic_observation.jpg",
            "134200-filament_change_planned_resumed.jpg",
            "134401-periodic_observation.jpg",
            "152603-filament_change_planned_resumed.jpg",
            "152804-periodic_observation.jpg",
        ],
    ),
    (
        "banded-sign-2026-11-29",
        &["091703-camera_look.jpg", "102650-periodic_observation.jpg"],
    ),
    // The funnel's frames taken printing: the two of the head parked at the
    // printer's own stop show the bed lowered off the plan's height, where the
    // server hands no finding (`printobserver-server`'s `recorded_prints`).
    (
        "petg-funnel-stalls-and-hairs",
        &[
            "01-sound.jpg",
            "03-resumed-after-stall.jpg",
            "04-first-hairs.jpg",
            "06-hairs-steady.jpg",
            "07-hairs-denser.jpg",
            "08-hairs-heavy.jpg",
        ],
    ),
];

/// The correction a print's checks were drawn through: the two-colour print's
/// camera had shifted from its calibration, and its first-layer pass put one
/// in force; every other print's camera stood where it was calibrated.
fn correction_of(case: &str, calibration: &CameraCalibration) -> Option<ViewCorrection> {
    (case == "two-colour-planned-change")
        .then(|| crate::recovery::correction_on(calibration, "134401-periodic_observation.jpg").0)
}

/// The check of `current` composed as the server composes one, with `earlier`
/// as the previous check's frame, at the position its print recorded for it.
fn place_of(case: &str, earlier: &str, current: &str) -> Option<Place> {
    place_through(
        case,
        earlier,
        current,
        correction_of(case, &calibration_of(case)).as_ref(),
    )
}

/// [`place_of`], drawn through the correction given.
fn place_through(
    case: &str,
    earlier: &str,
    current: &str,
    correction: Option<&ViewCorrection>,
) -> Option<Place> {
    let calibration = calibration_of(case);
    let index = index(case);
    let position = recorded_position_if_any(case, current)
        .unwrap_or_else(|| panic!("{case}/{current} records a file position"));
    let layer = index.layer_at(position).expect("a layer at the position");
    let toolpath = index.layer_toolpath(layer).expect("the layer reads back");
    let print_z = index.layer_z_mm(layer).expect("a height");
    let heads = index
        .planned_heads_before(position, QUEUED_MOVES)
        .expect("the spool reads")
        .map(|heads| heads.trail)
        .unwrap_or_default();
    let (current_jpeg, earlier_jpeg) = (frame(case, current), frame(case, earlier));
    compose_check_image(&CheckImageInputs {
        current_jpeg: &current_jpeg,
        current_at: Timestamp::now(),
        camera_snapshot_url: &calibration.camera_snapshot_url,
        previous: Some((&earlier_jpeg, Timestamp::now())),
        outlines: index.object_outlines(),
        active_object: index.object_at(position).unwrap_or(0),
        toolpath: &toolpath,
        object_layer_below: None,
        print_z_mm: print_z,
        calibration: &calibration,
        correction,
        file_position_bytes: Some(position),
        facts: None,
        head_trail_mm: &heads,
        reported_head_mm: None,
    })
    .unwrap_or_else(|error| panic!("{case}/{current} composes: {error}"))
    .place
}

/// A part that came loose and was pushed off its walls is measured moved, at
/// the first frame showing it, against each earlier frame.
#[test]
fn a_part_off_its_walls_is_measured_moved() {
    for (case, earlier, current) in MOVED {
        let place = place_of(case, earlier, current)
            .unwrap_or_else(|| panic!("{case}: {current} against {earlier} reads its sheet"));
        assert!(
            place.moved(),
            "{case}: {current} against {earlier} is measured moved: {place:?}"
        );
    }
}

/// The share of what had the part that a frame shows as bare sheet, said beside
/// the frames it was measured on; nothing where too little of the part is in
/// view for a verdict.
fn share_of(case: &str, earlier: &str, current: &str, place: Option<Place>) -> Option<f64> {
    let place = place?;
    println!("{case}: {current} against {earlier}: {place:?}");
    let exact = |count: usize| f64::from(u32::try_from(count).expect("a count of samples"));
    place
        .enough()
        .then(|| exact(place.emptied) / exact(place.had_part))
}

/// No frame of a print whose part stayed in place is measured moved, each
/// against the frame before it; and enough of them are measured at all that
/// the verdict is one the measurement could have given.
///
/// Nor is any near it: the first frame of every part that came loose stands
/// more than ten points of share clear of all of them, 40.2% against 28.8%.
/// Without sparing the samples whose colour the last check's frame already
/// had, it is 40.4% against 30.9%.
#[test]
fn no_frame_of_a_part_in_place_is_measured_moved() {
    let in_place = IN_PLACE
        .into_iter()
        .flat_map(|(case, files)| files.windows(2).map(move |pair| (case, pair[0], pair[1])))
        .filter(|(case, _, current)| recorded_position_if_any(case, current).is_some())
        .chain([
            (
                "petg-cone-2026-12-24",
                "053351-periodic_observation.jpg",
                "053552-periodic_observation.jpg",
            ),
            (
                "jar-top-petg-healthy",
                "agent-026-look-124827.jpg",
                "agent-029-obs-125301-p40.8.jpg",
            ),
        ]);
    let mut shares = Vec::new();
    for (case, earlier, current) in in_place {
        let place = place_of(case, earlier, current);
        assert!(
            !place.is_some_and(|place| place.moved()),
            "{case}: {current} against {earlier} is not measured moved: {place:?}"
        );
        shares.extend(share_of(case, earlier, current, place));
    }
    assert!(
        shares.len() >= 10,
        "at least ten frames in place are measured with enough of their part, not {shares:?}"
    );
    let highest = shares.into_iter().fold(0.0, f64::max);
    let lowest_moved = MOVED
        .into_iter()
        .filter_map(|(case, earlier, current)| {
            share_of(case, earlier, current, place_of(case, earlier, current))
        })
        .fold(1.0, f64::min);
    assert!(
        lowest_moved - highest > 0.105,
        "the lowest share of a part that moved, {lowest_moved:.3}, stands clear of the highest of one in place, {highest:.3}"
    );
}

/// The PETG cone of 24 December 2026 was paused at layer 16 on this
/// measurement alone; a person looked, and it had not moved. Its smooth black
/// side, in the head's shadow, was read as bare sheet. It is not measured
/// moved through the correction its print was drawn through, nor through
/// none, and enough of it is read for that to be a verdict.
#[test]
fn a_smooth_black_part_in_shadow_is_not_measured_moved() {
    let recorded = ViewCorrection::translation([0.028_715, -9.798_498], Vec::new());
    for correction in [Some(&recorded), None] {
        let place = place_through(
            "petg-cone-2026-12-24",
            "053351-periodic_observation.jpg",
            "053552-periodic_observation.jpg",
            correction,
        )
        .expect("the cone's frames read their sheet");
        assert!(
            place.had_part >= MIN_SAMPLES && !place.moved() && place.in_place(),
            "the cone in place is not measured moved: {place:?}"
        );
    }
}

/// Two frames whose share lies between in place and moved, which settles
/// nothing as a second frame: the jar top 48 seconds after it was measured
/// moved, dragged partly back over its place, and one that never moved, most
/// of it under the head. No share tells the two apart.
#[test]
fn a_share_between_in_place_and_moved_settles_nothing() {
    for (case, earlier, current) in [
        (
            "jar-top-wrong-material-detach-spaghetti",
            "agent-024-look-193624.jpg",
            "agent-027-look-194001.jpg",
        ),
        (
            "jar-top-petg-healthy",
            "agent-026-look-124827.jpg",
            "agent-029-obs-125301-p40.8.jpg",
        ),
    ] {
        let place = place_of(case, earlier, current)
            .unwrap_or_else(|| panic!("{case}: {current} against {earlier} reads its sheet"));
        assert!(
            place.enough() && !place.moved() && !place.in_place(),
            "{case}: {current} against {earlier} settles nothing: {place:?}"
        );
    }
}
