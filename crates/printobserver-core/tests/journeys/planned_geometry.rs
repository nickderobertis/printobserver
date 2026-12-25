//! The planned geometry the index answers from real `PrusaSlicer` G-code:
//! object outlines, which object a position lays, and each layer's toolpath
//! read back from the print's spool, through the real core over its printer
//! fake, which counts every whole-file read.
//!
//! The fixtures are plain copies of recorded cases' slices
//! (`tests/fixtures/real-prints/README.md`); each is checked here against an
//! independent direct parse of the same bytes written in this file.

use core::fmt::Write as _;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use printobserver_core::{
    ExtrusionKind, GcodeIndex, LayerRef, PrintRecord, ToolpathSegment, block_on, spool_path,
};
use printobserver_printer_api::PrinterState;

use crate::world::{World, permissive_envelope};

/// The PETG jar top: one labelled object, with support, bridge and overhang.
const JAR_TOP: &str = include_str!("../fixtures/real-prints/jar-top-petg.gcode");

/// The first six layers of a seven-object plate.
const SEVEN_OBJECTS: &str =
    include_str!("../fixtures/real-prints/seven-object-plate-first-layers.gcode");

/// The file name the printer fake serves, as `World::open_print` names it.
const FILE: &str = "benchy.gcode";

/// A spool directory of this test's own.
fn spool_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "printobserver-spool-{name}-{}",
        printobserver_types::PrintId::new()
    ));
    std::fs::create_dir_all(&dir).expect("the spool directory is made");
    dir
}

/// A world printing `text`, spooling under `dir` when given one.
fn printing(text: &str, dir: Option<PathBuf>) -> (World, PrintRecord) {
    let world = World::with_config(permissive_envelope(), |config| {
        config.gcode_spool_dir = dir;
    });
    world.printer.holds_gcode(FILE, text);
    world
        .printer
        .reports_job(Some(FILE), PrinterState::Printing);
    world.printer.reports_state(PrinterState::Printing);
    let size = i64::try_from(text.len()).expect("a file fits");
    world.printer.reports_position(Some(size / 3), Some(size));
    let print = world.open_print(7);
    (world, print)
}

/// The print's index, built through the core.
fn index_of(world: &World, print: &PrintRecord) -> Arc<GcodeIndex> {
    block_on(world.core.print_gcode_index(print.id)).expect("the index is built")
}

/// One move a direct parse finds: a line, or an arc with its centre.
#[derive(Debug, Clone, Copy)]
struct Direct {
    /// Where it starts.
    from: [f64; 2],
    /// Where it ends.
    to: [f64; 2],
    /// The arc's centre, for `G2`/`G3`.
    centre: Option<[f64; 2]>,
    /// The `;TYPE:` in force.
    kind: ExtrusionKind,
    /// The object laying it, by its `M486` number.
    object: Option<i64>,
    /// The `;WIDTH:` in force.
    width: f64,
    /// The byte offset just past its line.
    ends_at: u64,
}

/// One layer of a direct parse.
#[derive(Debug, Default)]
struct DirectLayer {
    /// Its `;Z:`.
    z: f64,
    /// Its extrusion moves.
    moves: Vec<Direct>,
}

/// The number after `letter` in a move's words.
fn word(code: &str, letter: char) -> Option<f64> {
    code.split_whitespace()
        .skip(1)
        .find_map(|token| token.strip_prefix(letter)?.parse().ok())
}

/// The kind each `;TYPE:` label is drawn as, written out here rather than
/// read from the core so that the mapping itself is under test.
fn kind_named(name: &str) -> ExtrusionKind {
    match name {
        "External perimeter" | "Perimeter" => ExtrusionKind::Wall,
        "Internal infill" => ExtrusionKind::SparseInfill,
        "Solid infill" | "Gap fill" => ExtrusionKind::SolidInfill,
        "Top solid infill" => ExtrusionKind::TopSolidInfill,
        "Support material" | "Support material interface" => ExtrusionKind::Support,
        "Bridge infill" => ExtrusionKind::Bridge,
        "Overhang perimeter" => ExtrusionKind::Overhang,
        _ => ExtrusionKind::Other,
    }
}

/// Parse a slice straight from its text: every extrusion move of every layer,
/// independently of the index's reader.
fn direct(text: &str) -> Vec<DirectLayer> {
    let mut layers: Vec<DirectLayer> = Vec::new();
    let (mut x, mut y, mut e) = (0.0, 0.0, 0.0);
    let (mut relative_axes, mut relative_e) = (false, false);
    let mut kind = ExtrusionKind::Other;
    let mut object = None;
    let mut width = 0.0;
    let mut ends_at = 0_u64;
    for line in text.split_inclusive('\n') {
        ends_at += u64::try_from(line.len()).expect("a line fits");
        let line = line.trim();
        if let Some(value) = line.strip_prefix(";WIDTH:") {
            width = value.trim().parse().expect("a width");
            continue;
        }
        if line == ";LAYER_CHANGE" {
            layers.push(DirectLayer::default());
            continue;
        }
        if let Some(z) = line.strip_prefix(";Z:") {
            if let Some(layer) = layers.last_mut() {
                layer.z = z.parse().expect("a height");
            }
            continue;
        }
        if let Some(name) = line.strip_prefix(";TYPE:") {
            kind = kind_named(name.trim());
            continue;
        }
        let code = line.split(';').next().unwrap_or_default().trim();
        match code.split_whitespace().next() {
            Some("G90") => relative_axes = false,
            Some("G91") => relative_axes = true,
            Some("M82") => relative_e = false,
            Some("M83") => relative_e = true,
            Some("G92") => {
                if let Some(value) = word(code, 'E') {
                    e = value;
                }
            }
            Some("M486") => {
                if let Some(number) = code
                    .split_whitespace()
                    .find_map(|token| token.strip_prefix('S')?.parse::<i64>().ok())
                {
                    object = (number >= 0).then_some(number);
                }
            }
            Some(head @ ("G0" | "G1" | "G2" | "G3")) => {
                let (nx, ny) = if relative_axes {
                    (
                        x + word(code, 'X').unwrap_or(0.0),
                        y + word(code, 'Y').unwrap_or(0.0),
                    )
                } else {
                    (word(code, 'X').unwrap_or(x), word(code, 'Y').unwrap_or(y))
                };
                let fed = word(code, 'E').map_or(0.0, |value| {
                    if relative_e || relative_axes {
                        e += value;
                        value
                    } else {
                        let fed = value - e;
                        e = value;
                        fed
                    }
                });
                let arc = matches!(head, "G2" | "G3");
                let moved = (nx - x).hypot(ny - y) > 1e-6;
                if fed > 0.0 && (moved || arc) {
                    let centre = arc.then(|| {
                        [
                            x + word(code, 'I').unwrap_or(0.0),
                            y + word(code, 'J').unwrap_or(0.0),
                        ]
                    });
                    if let Some(layer) = layers.last_mut() {
                        layer.moves.push(Direct {
                            from: [x, y],
                            to: [nx, ny],
                            centre,
                            kind,
                            object,
                            width,
                            ends_at,
                        });
                    }
                }
                x = nx;
                y = ny;
            }
            _ => {}
        }
    }
    layers
}

/// Whether two points are the same to within an f32's rounding of bed
/// millimetres.
fn same(a: [f32; 2], b: [f64; 2]) -> bool {
    (f64::from(a[0]) - b[0]).abs() < 1e-3 && (f64::from(a[1]) - b[1]).abs() < 1e-3
}

/// Hold a toolpath's segments to a direct parse's moves: a line is one equal
/// segment; an arc is a chain of chords from its start to its end, every
/// vertex on its circle, each the arc's kind.
fn assert_toolpath_matches(segments: &[ToolpathSegment], moves: &[Direct]) {
    let mut at = 0;
    for (number, expected) in moves.iter().enumerate() {
        let first = segments
            .get(at)
            .unwrap_or_else(|| panic!("move {number} has a segment"));
        assert!(
            same(first.from_mm, expected.from),
            "move {number} starts where parsed"
        );
        assert_eq!(first.kind, expected.kind, "move {number} keeps its kind");
        assert!(
            (f64::from(first.width_mm) - expected.width).abs() < 1e-4,
            "move {number} keeps its width"
        );
        assert_eq!(
            first.ends_at, expected.ends_at,
            "move {number} ends its line where parsed"
        );
        if let Some(centre) = expected.centre {
            let radius = (expected.from[0] - centre[0]).hypot(expected.from[1] - centre[1]);
            loop {
                let chord = segments[at];
                assert_eq!(chord.kind, expected.kind);
                assert_eq!(chord.ends_at, expected.ends_at);
                let off = (f64::from(chord.to_mm[0]) - centre[0])
                    .hypot(f64::from(chord.to_mm[1]) - centre[1])
                    - radius;
                assert!(
                    off.abs() < 1e-2,
                    "move {number}'s chord leaves its circle by {off}"
                );
                at += 1;
                if same(chord.to_mm, expected.to) {
                    break;
                }
            }
        } else {
            assert!(
                same(first.to_mm, expected.to),
                "move {number} ends where parsed"
            );
            at += 1;
        }
    }
    assert_eq!(at, segments.len(), "no segment beyond the parsed moves");
}

/// Each layer chosen to carry support, bridge and overhang moves reads back
/// from the spool as exactly the moves a direct parse of that layer gives, each
/// with its `;TYPE:`'s kind, while the printer serves one whole-file read for
/// the index and every toolpath asked; and the context's plan is the same with
/// a spool as without one.
#[test]
fn a_layers_toolpath_is_read_from_the_spool_as_the_file_plans_it() {
    let dir = spool_dir("toolpath");
    let (world, print) = printing(JAR_TOP, Some(dir.clone()));
    let index = index_of(&world, &print);
    let parsed = direct(JAR_TOP);
    assert_eq!(parsed.len(), index.layer_count());

    let wanted = [
        ExtrusionKind::Support,
        ExtrusionKind::Bridge,
        ExtrusionKind::Overhang,
        ExtrusionKind::SparseInfill,
        ExtrusionKind::SolidInfill,
        ExtrusionKind::TopSolidInfill,
    ];
    let mut seen = BTreeMap::new();
    for (number, layer) in parsed.iter().enumerate() {
        for kind in wanted {
            if layer.moves.iter().any(|one| one.kind == kind) {
                seen.entry(format!("{kind:?}")).or_insert(number);
            }
        }
    }
    assert_eq!(
        seen.len(),
        wanted.len(),
        "the slice plans every kind asked for"
    );
    for number in seen.into_values() {
        let toolpath = index
            .layer_toolpath(LayerRef::of_index(number))
            .expect("the layer reads back from the spool");
        assert!((f64::from(toolpath.z_mm) - parsed[number].z).abs() < 1e-4);
        assert_toolpath_matches(&toolpath.segments, &parsed[number].moves);
    }
    let first = index
        .layer_toolpath(LayerRef::of_index(0))
        .expect("the first layer reads back");
    assert_toolpath_matches(&first.segments, &parsed[0].moves);
    assert!(
        spool_path(&dir, print.id).exists(),
        "the spool is there while the print is open"
    );

    let spooled = world.context(print.id).expect("the context reads").slicer;
    assert_eq!(
        world.printer.gcode_reads(FILE),
        1,
        "one read across the index and every toolpath"
    );

    let (plain, plain_print) = printing(JAR_TOP, None);
    let unspooled = plain
        .context(plain_print.id)
        .expect("the context reads")
        .slicer;
    assert!(spooled.is_some());
    assert_eq!(
        printobserver_types::serde_json::to_vec(&spooled).expect("serialises"),
        printobserver_types::serde_json::to_vec(&unspooled).expect("serialises"),
        "the context's plan is byte for byte the same with a spool"
    );
    assert_eq!(
        index_of(&plain, &plain_print).layer_toolpath(LayerRef::of_index(0)),
        Err(printobserver_core::SpoolError::NoSpool)
    );
    assert_eq!(
        index.layer_toolpath(LayerRef::of_index(index.layer_count())),
        Err(printobserver_core::SpoolError::UnknownLayer)
    );
    let spooled = spool_path(&dir, print.id);
    let length = std::fs::metadata(&spooled)
        .expect("the spool is there")
        .len();
    std::fs::File::options()
        .write(true)
        .open(&spooled)
        .and_then(|file| file.set_len(length / 2))
        .expect("the spool is cut short");
    let last = LayerRef::of_index(index.layer_count() - 1);
    assert!(
        matches!(
            index.layer_toolpath(last),
            Err(printobserver_core::SpoolError::Io { .. })
        ),
        "a layer past a spool cut short is a read that failed, not a short layer"
    );
    std::fs::remove_file(&spooled).expect("the spool is removed");
    assert!(
        matches!(
            index.layer_toolpath(LayerRef::of_index(0)),
            Err(printobserver_core::SpoolError::Io { .. })
        ),
        "a spool gone from under the index is a read that failed, not an empty layer"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// A spool directory nothing can be written in leaves an index with no
/// toolpaths, and the context's plan is answered all the same.
#[test]
fn a_spool_that_cannot_be_created_leaves_the_plan_without_toolpaths() {
    let nowhere = spool_dir("nowhere").join("not-a-directory");
    let (world, print) = printing(SEVEN_OBJECTS, Some(nowhere));
    let index = index_of(&world, &print);
    assert_eq!(index.object_outlines().len(), 7, "the outlines are planned");
    assert_eq!(
        index.layer_toolpath(LayerRef::of_index(0)),
        Err(printobserver_core::SpoolError::NoSpool)
    );
    assert!(
        world
            .context(print.id)
            .expect("the context reads")
            .slicer
            .is_some()
    );
}

/// A support-only layer's nearest object layer is the one below that lays the
/// part, any other layer is its own, and the first object layer ends where
/// the next layer's `;LAYER_CHANGE` begins.
#[test]
fn a_support_only_layer_shows_the_part_below_it() {
    let dir = spool_dir("support-only");
    let (world, print) = printing(JAR_TOP, Some(dir.clone()));
    let index = index_of(&world, &print);
    let parsed = direct(JAR_TOP);
    let lays_part = |layer: &DirectLayer| layer.moves.iter().any(|one| !one.kind.is_support());
    let support_only = parsed
        .iter()
        .position(|layer| !layer.moves.is_empty() && !lays_part(layer))
        .expect("the slice has a support-only layer");
    let below = parsed[..support_only]
        .iter()
        .rposition(lays_part)
        .expect("a part layer below it");
    assert_eq!(
        index.object_layer_at_or_below(LayerRef::of_index(support_only)),
        Some(LayerRef::of_index(below))
    );
    assert_eq!(
        index.object_layer_at_or_below(LayerRef::of_index(below)),
        Some(LayerRef::of_index(below))
    );
    let toolpath = index
        .layer_toolpath(LayerRef::of_index(support_only))
        .expect("the layer reads back");
    assert!(!toolpath.carries_object_extrusion());

    let first = parsed.iter().position(lays_part).expect("a part layer");
    let (layer, ends) = index.first_object_layer().expect("the part is laid");
    assert_eq!(layer, LayerRef::of_index(first));
    let next_change = JAR_TOP
        .match_indices(";LAYER_CHANGE")
        .nth(first + 1)
        .map(|(at, _)| u64::try_from(at).expect("an offset"))
        .expect("a next layer");
    assert_eq!(ends, next_change);
    assert_eq!(
        index.layer_at(ends),
        Some(layer),
        "its last byte is still it"
    );
    assert_eq!(
        index.layer_at(ends + 20),
        Some(LayerRef::of_index(first + 1)),
        "past the next change line is the next layer"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// Whether a point lies inside a counter-clockwise polygon, within `slack`.
fn inside(hull: &[[f32; 2]], point: [f64; 2], slack: f64) -> bool {
    hull.iter().enumerate().all(|(at, a)| {
        let b = hull[(at + 1) % hull.len()];
        let (ax, ay) = (f64::from(a[0]), f64::from(a[1]));
        let (bx, by) = (f64::from(b[0]), f64::from(b[1]));
        let cross = (bx - ax) * (point[1] - ay) - (by - ay) * (point[0] - ax);
        cross / (bx - ax).hypot(by - ay).max(1e-9) >= -slack
    })
}

/// A real seven-object plate gives one outline per labelled object, in the
/// plan's object order, each within that object's bed rectangle, holding every
/// point laid for it, at most 64 vertices; every position inside a labelled
/// block names that block's object; and the same plate with its labels taken
/// out gives one outline over all of it.
#[test]
fn each_labelled_object_has_its_outline_and_owns_its_blocks() {
    let dir = spool_dir("objects");
    let (world, print) = printing(SEVEN_OBJECTS, Some(dir.clone()));
    let index = index_of(&world, &print);
    let plan = index.plan_at(0);
    let outlines = index.object_outlines();
    assert_eq!(outlines.len(), 7);
    assert_eq!(outlines.len(), plan.objects.len());

    let mut laid: BTreeMap<i64, Vec<[f64; 2]>> = BTreeMap::new();
    for layer in direct(SEVEN_OBJECTS) {
        for one in layer.moves {
            if let Some(object) = one.object {
                laid.entry(object).or_default().extend([one.from, one.to]);
            }
        }
    }
    let numbers: Vec<i64> = laid.keys().copied().collect();
    for ((outline, area), number) in outlines.iter().zip(&plan.objects).zip(&numbers) {
        assert!(outline.hull_mm.len() >= 3 && outline.hull_mm.len() <= 64);
        for vertex in &outline.hull_mm {
            let edge = |at: usize| f64::from(i32::try_from(area[at]).expect("a bed edge"));
            let within = f64::from(vertex[0]) >= edge(0) - 0.1
                && f64::from(vertex[0]) <= edge(2) + 0.1
                && f64::from(vertex[1]) >= edge(1) - 0.1
                && f64::from(vertex[1]) <= edge(3) + 0.1;
            assert!(within, "object {number}'s outline lies inside its bed area");
        }
        for point in &laid[number] {
            assert!(
                inside(&outline.hull_mm, *point, 1e-3),
                "object {number} holds {point:?}"
            );
        }
    }

    let mut blocks = 0;
    let mut cursor = 0;
    let lines: Vec<&str> = SEVEN_OBJECTS.split_inclusive('\n').collect();
    let mut offsets = Vec::with_capacity(lines.len());
    for line in &lines {
        offsets.push(cursor);
        cursor += line.len();
    }
    for (at, line) in lines.iter().enumerate() {
        let Some(number) = line
            .trim()
            .strip_prefix("M486 S")
            .and_then(|n| n.parse::<i64>().ok())
        else {
            continue;
        };
        let Some(rank) = numbers.iter().position(|held| *held == number) else {
            continue;
        };
        let start = offsets[at] + line.len();
        let end = lines[at + 1..]
            .iter()
            .position(|next| next.starts_with("M486 S"))
            .map_or(SEVEN_OBJECTS.len(), |next| offsets[at + 1 + next]);
        for position in [
            start,
            usize::midpoint(start, end),
            end.saturating_sub(1).max(start),
        ] {
            let position = u64::try_from(position).expect("an offset");
            assert_eq!(
                index.object_at(position),
                Some(rank),
                "inside object {number}'s block"
            );
        }
        blocks += 1;
    }
    assert!(blocks >= 7, "every object's blocks were checked");
    assert_eq!(
        index.object_at(0),
        None,
        "nothing is laid before the first block"
    );

    let unlabelled: String = SEVEN_OBJECTS
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("M486"))
        .collect();
    let (unlabelled_world, unlabelled_print) = printing(&unlabelled, None);
    let whole = index_of(&unlabelled_world, &unlabelled_print);
    assert_eq!(whole.object_outlines().len(), 1);
    assert_eq!(whole.object_at(12_345), Some(0));
    for outline in outlines {
        for vertex in &outline.hull_mm {
            let corner = [f64::from(vertex[0]), f64::from(vertex[1])];
            assert!(inside(&whole.object_outlines()[0].hull_mm, corner, 0.5));
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// The spool is deleted when the print closes, and a start-up sweep deletes
/// any left for a print that is no longer open.
#[test]
fn the_spool_goes_when_the_print_closes_and_strays_are_swept() {
    let dir = spool_dir("closing");
    let (world, print) = printing(SEVEN_OBJECTS, Some(dir.clone()));
    let _ = index_of(&world, &print);
    let spool = spool_path(&dir, print.id);
    assert!(spool.exists());

    let stray = spool_path(&dir, printobserver_types::PrintId::new());
    std::fs::write(&stray, b"G1 X0").expect("a stray is written");
    let unrelated = dir.join("notes.txt");
    std::fs::write(&unrelated, b"kept").expect("an unrelated file is written");
    let not_a_print = dir.join("benchy.gcode");
    std::fs::write(&not_a_print, b"G1 X0").expect("a G-code no print names is written");
    block_on(world.core.sweep_gcode_spools()).expect("the sweep runs");
    assert!(!stray.exists(), "a spool of no open print is swept");
    assert!(spool.exists(), "the open print's spool stays");
    assert!(unrelated.exists(), "a file that is no spool is left alone");
    assert!(
        not_a_print.exists(),
        "a G-code file named for no print is no spool"
    );
    assert!(
        block_on(
            world
                .core
                .print_gcode_index(printobserver_types::PrintId::new())
        )
        .is_none(),
        "a print the store does not hold has no index"
    );
    let (unspooled, _) = printing(SEVEN_OBJECTS, None);
    block_on(unspooled.core.sweep_gcode_spools())
        .expect("with no spool directory, nothing to sweep");

    world
        .printer
        .reports_job(Some(FILE), PrinterState::Operational);
    world.printer.reports_state(PrinterState::Operational);
    let _ = block_on(world.core.settle_with_printer()).expect("the print is settled");
    assert!(
        world
            .store
            .print_now(print.id)
            .and_then(|held| held.ended_at)
            .is_some(),
        "the print closed"
    );
    assert!(!spool.exists(), "the spool went with the print");
    assert!(
        block_on(world.core.print_gcode_index(print.id)).is_none(),
        "a print that has ended has no index"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The spool also goes when the operator closes a print the printer no longer
/// runs.
#[test]
fn the_spool_goes_when_the_operator_closes_the_print() {
    let dir = spool_dir("operator-close");
    let (world, print) = printing(SEVEN_OBJECTS, Some(dir.clone()));
    let _ = index_of(&world, &print);
    let spool = spool_path(&dir, print.id);
    assert!(spool.exists());
    world.printer.reports_job(None, PrinterState::Operational);
    world.printer.reports_state(PrinterState::Operational);
    let answered = world
        .request(
            print.id,
            printobserver_core::PrintAction::ClosePrint {
                outcome: printobserver_core::PrintOutcome::Cancelled,
                reason: "the operator closes a print nothing runs".to_owned(),
                actor: printobserver_core::Actor::Operator,
            },
        )
        .expect("the close is recorded");
    assert_eq!(
        answered.record.decision,
        printobserver_core::PolicyDecision::Accepted,
        "{answered:?}"
    );
    assert!(!spool.exists(), "the spool went with the operator's close");
    let _ = std::fs::remove_dir_all(dir);
}

/// A layer's toolpath is read in the positioning modes in force where the
/// layer begins — relative axes and absolute extrusion set before its
/// `;LAYER_CHANGE` — and an arc is cut into chords no longer than half a
/// millimetre, up to 4096 of them for one arc.
#[test]
fn a_layer_is_read_in_the_modes_its_start_inherits_and_arcs_are_cut_into_short_chords() {
    use printobserver_printer_api::GcodeSink as _;

    let text = "\
;LAYER_CHANGE
;Z:0.2
G90
M83
;TYPE:External perimeter
G1 X10 Y10
G1 X20 Y10 E1
G91
M82
G92 E0
;LAYER_CHANGE
;Z:0.4
G1 X0 Y10 E1
G1 X5 Y0 E1
G1 X5 Y0 E2
G90
G2 X30 Y20 I0 J-1000 E5
G3 X40 Y20 I5 J0 E6
";
    let dir = spool_dir("modes");
    let mut builder = printobserver_core::IndexBuilder::spooling(dir.join("modes.gcode"))
        .expect("the spool is created");
    let _ = builder.take(text.as_bytes());
    let index = builder.finish();
    let toolpath = index
        .layer_toolpath(LayerRef::of_index(1))
        .expect("the layer reads back");
    let lines: Vec<([f32; 2], [f32; 2])> = toolpath.segments[..3]
        .iter()
        .map(|segment| (segment.from_mm, segment.to_mm))
        .collect();
    assert_eq!(
        lines,
        vec![
            ([20.0, 10.0], [20.0, 20.0]),
            ([20.0, 20.0], [25.0, 20.0]),
            ([25.0, 20.0], [30.0, 20.0]),
        ],
        "relative axes, with extrusion relative under G91 as firmware reads it"
    );
    let arcs = &toolpath.segments[3..];
    let length = |segment: &ToolpathSegment| {
        f64::from(segment.to_mm[0] - segment.from_mm[0])
            .hypot(f64::from(segment.to_mm[1] - segment.from_mm[1]))
    };
    assert_eq!(
        arcs.len() - 32,
        4096,
        "a whole circle of radius 1 m is cut into the cap"
    );
    for chord in &arcs[4096..] {
        assert!(
            length(chord) <= 0.5 + 1e-3,
            "a chord of {} mm",
            length(chord)
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A file planning no colour change expects no colour of a check, though it
/// was sliced naming one: the PETG jar top names `#FF8000` and was printed in
/// black, and its sliced colour says nothing of the spool loaded.
#[test]
fn a_file_planning_no_colour_change_expects_no_colour() {
    let (world, print) = printing(JAR_TOP, Some(spool_dir("no-change-colour")));
    let index = index_of(&world, &print);
    assert!(JAR_TOP.contains("; filament_colour = #FF8000"));
    let layer = LayerRef::of_index(10);
    let path = index.layer_toolpath(layer).expect("the spool holds it");
    let position = path.segments[0].ends_at;
    let facts = index.layer_facts(position, &path).expect("a layer's facts");
    assert_eq!(facts.number, 11);
    assert_eq!(facts.expected_colour, None);
    assert!(facts.change.is_none());
    let lines = facts.lines();
    assert!(
        lines[0].contains("no colour expected; no change ahead"),
        "{lines:?}"
    );
    assert!(
        lines.iter().all(|line| !line.contains("#FF8000")),
        "{lines:?}"
    );
}

/// How many separate pieces a file's first layer stands on the bed.
fn pieces_of(name: &str, text: &str) -> usize {
    let dir = spool_dir(name);
    let (world, print) = printing(text, Some(dir.clone()));
    let first = index_of(&world, &print)
        .layer_toolpath(LayerRef::of_index(0))
        .expect("the first layer reads back");
    let _ = std::fs::remove_dir_all(dir);
    first.separate_pieces()
}

/// A made-up first layer: each square's corner and side, in millimetres, laid
/// as one labelled object's walls.
fn squares(corners: &[([f64; 2], f64)]) -> String {
    let mut text = String::from("M83\n;LAYER_CHANGE\n;Z:0.2\nM486 S0\n;TYPE:External perimeter\n");
    for ([x, y], side) in corners {
        writeln!(text, "G1 X{x} Y{y}").expect("text is writable");
        for (dx, dy) in [(1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)] {
            writeln!(text, "G1 X{} Y{} E1", x + dx * side, y + dy * side)
                .expect("text is writable");
        }
    }
    text.push_str("M486 S-1\n");
    text
}

/// How many pieces a first layer stands on the bed is read from what it lays,
/// not from the file's object labels: two parts of one labelled object are two,
/// parts nearly touching are one, and a skirt round a part is no piece.
#[test]
fn the_first_layers_separate_pieces_are_counted_whatever_the_file_labels() {
    // Recorded slices: one part over support, one with a brim, and two plates of
    // several labelled objects, each of which is one piece.
    for (name, text, objects) in [
        ("pieces-jar", JAR_TOP, 1),
        (
            "pieces-brim",
            include_str!("../fixtures/real-prints/jar-top-brim.gcode"),
            1,
        ),
        ("pieces-seven", SEVEN_OBJECTS, 7),
        (
            "pieces-air",
            include_str!("../fixtures/real-prints/air-print-plate-three-layers.gcode"),
            10,
        ),
    ] {
        assert_eq!(pieces_of(name, text), objects, "{name}");
    }

    let part = ([50.0, 50.0], 20.0);
    for (name, laid, pieces) in [
        ("one part", vec![part], 1),
        (
            "two parts of one object",
            vec![part, ([90.0, 50.0], 10.0)],
            2,
        ),
        (
            "parts a millimetre apart",
            vec![part, ([71.0, 50.0], 10.0)],
            1,
        ),
        ("a skirt round a part", vec![part, ([40.0, 40.0], 40.0)], 1),
        (
            "a skirt round two parts",
            vec![part, ([90.0, 50.0], 10.0), ([40.0, 40.0], 70.0)],
            2,
        ),
        ("nothing laid", Vec::new(), 0),
    ] {
        assert_eq!(pieces_of("made-up", &squares(&laid)), pieces, "{name}");
    }
}
