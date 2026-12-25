//! What the slicer planned to print at each height, indexed once per print
//! from the print's own G-code.
//!
//! A supervising agent judging a frame needs to know what *should* be there:
//! a support tower, a bridge or an overhang the slicer planned looks, to a
//! camera, much like a defect. The slicer wrote that plan into the file, and
//! this module reads it: one streamed pass over the whole file builds a
//! [`GcodeIndex`], and every check after that reads the plan at the print's
//! current file position from the index rather than from the file. The agent
//! is handed only what is derived — a [`SlicerPlan`] — and never a line of
//! G-code.
//!
//! # What is read
//!
//! * `;LAYER_CHANGE` starts a layer and the `;Z:` after it is its height: the
//!   markers `PrusaSlicer` writes. The last layer's height is the final one.
//! * `;TYPE:<name>` names what the moves after it extrude — `Perimeter`,
//!   `Support material`, `Bridge infill` — and a layer's types are those under
//!   which any move of that layer laid material. `Custom` is left out: it
//!   labels the slicer's own start and end G-code rather than the part.
//!   `;WIDTH:<mm>` is the extrusion width the moves after it are laid at,
//!   which a layer's toolpath carries on each segment.
//! * `M73 P<percent> R<minutes>` is the slicer's own estimate of the time
//!   left, in the normal mode. The silent mode's `M73 Q<percent> S<minutes>`
//!   is ignored.
//! * `M221 S<percent>` sets the flow factor and `M106 S<0–255>` the part
//!   cooling fan, which `M107` turns off; a fan named by a `P` other than `0`
//!   is not the part-cooling fan.
//! * `M104 S<c>` and `M109 S<c>` or `R<c>` set the nozzle's target, for
//!   tool 0 when they name no `T` or name `T0`: the target the file holds the
//!   nozzle at from that line on, which the agent's corrections and the speed
//!   rule are measured from ([`crate::nozzle_follow`]). `M220 S<percent>` is a
//!   speed the file sets, which is how one the host sends is told to be the
//!   file's own rather than somebody else's.
//! * `M486 S<n>` starts laying down object `n` and `M486 S-1` stops; an
//!   `M486 A<name>` labels the file's objects too, though no name is kept. An
//!   object's bed area is the rectangle every move laying material for it
//!   reached — an arc's the extremes of the part of its circle it sweeps, so a
//!   footprint is never smaller than what was laid and a nearly straight arc
//!   about a far centre is no larger than the line it nearly is — read to the
//!   nearest tenth of a millimetre and then widened to whole millimetres.
//! * `M600` is a planned colour change and `M601` a planned pause, each a
//!   [`PlannedChange`] at the offset of its line's first byte. The layer it
//!   belongs to is the first that lays material after it, which in
//!   `PrusaSlicer`'s output is the layer whose `;LAYER_CHANGE` it follows. An
//!   `M600`'s colour is the `;COLOR_CHANGE,T<n>,#RRGGBB` on the line just
//!   before it; the colour before the first change is the config block's
//!   `; filament_colour = `, the first tool's when it lists several.
//! * `M73 C<minutes>` is the slicer's count of the minutes to the next change.
//!   The filament each stretch between changes feeds is the net of its
//!   extrusion moves, counted as `OctoPrint`'s own reader counts what a print
//!   fed, so a stretch's length is what the spool feeding it is charged.
//! * `M141 S<c>`, `M191 S<c>` and `M191 R<c>` set the chamber's target, and
//!   `M106 P3` and `M107 P3` its fans: each is kept, in file order, up to
//!   [`CHAMBER_COMMAND_LIMIT`] of them, which is how a chamber command the
//!   printer is sent is told to be the file's own rather than a person's.
//! * `M593` sets input shaping: a bare `X` or `Y` names its axis, `T` its
//!   type, `F` its frequency and `D` its damping. Each is kept, with where it
//!   is, up to [`CHAMBER_COMMAND_LIMIT`] of them, which is what a resume puts
//!   back of it ([`crate::resume_restore`]).
//!
//! Everything else is a move or nothing to this reader: `G0`–`G3` with
//! `G90`/`G91`, `M82`/`M83`, `G92` and `G28` are followed so that what laid
//! material, and where, is known; a comment is not a command, a leading
//! `N<line number>` is not a word, and `*<checksum>` ends the line.
//!
//! # The planned geometry
//!
//! The same read records each object's outline, where each object's labelled
//! block starts and each layer's byte range, and — when the supervisor is
//! given a spool directory — copies the file's bytes to a per-print spool, so
//! a layer's toolpath ([`crate::toolpath`]) is read back from the spool rather
//! than from a second read of the printer's file. The spool is deleted when
//! the print closes, and at start-up for any print no longer open.
//!
//! # Where a position falls
//!
//! A line counts when every byte of it, its newline included, lies before the
//! position — `OctoPrint`'s file position is the offset after the last line it
//! read. So a marker the printer has read is in force, and one it is part-way
//! through is not yet.
//!
//! # Once per print
//!
//! [`GcodeIndexes`] holds each print's index in memory for as long as this
//! process runs. The first check or context read after a print starts builds
//! it; a read arriving while it is being built waits for that build rather
//! than starting a second, and no read after it touches the file. A read that
//! failed builds nothing, so the next one tries again; a file whose markers
//! are missing builds an index that says so ([`PlanFact`]), which is not a
//! failure.

use core::future::Future;
use core::ops::ControlFlow;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use printobserver_printer_api::{
    ChamberCommand, ChamberFanMode, GcodeSink, InputShaping, ShapedAxis,
};
use printobserver_types::contract::Sample;
use printobserver_types::schemars::JsonSchema;
use printobserver_types::serde::{Deserialize, Serialize};
use printobserver_types::{PrintId, Timestamp};

use crate::toolpath::{
    ChangeFact, ExtrusionKind, LayerFacts, LayerRef, LayerToolpath, ObjectOutline, Reach,
    SpoolError, ToolpathSegment,
};

/// The longest line this reader holds; anything longer is no line it reads.
///
/// G-code lines are tens of bytes. A bound keeps a file that is not G-code
/// from being held in memory a line at a time.
const LINE_LIMIT: usize = 4096;

/// The most distinct extrusion types one index names; a file naming more is
/// no slicer's output, and its further types are not recorded.
const TYPE_LIMIT: usize = 64;

/// How long before a check an earlier frame is, at the least, for the height
/// laid since it to be one a camera shows: half an hour.
const RISE_WINDOW_S: i64 = 30 * 60;

/// How many layers below the current one a frame shows, and so how far down a
/// bridge or an overhang the fan should still be cooling is looked for.
const LAYERS_SHOWN_BELOW: usize = 5;

/// The flow factor under which a wall is laid starved of material.
const FLOW_WELL_UNDER_ONE: f64 = 0.9;

/// The types a part-cooling fan holds up: what is laid over air.
const OVER_AIR: [&str; 2] = ["Bridge infill", "Overhang perimeter"];

/// The types that hold a part up rather than make it.
const SUPPORTS: [&str; 2] = ["Support material", "Support material interface"];

/// The types a wall is laid as.
const WALLS: [&str; 2] = ["Perimeter", "External perimeter"];

/// The most objects one index names, for the same reason.
const OBJECT_LIMIT: usize = 1024;

/// The largest axis word read as a place, in millimetres: ten metres, far
/// past any machine's travel. A word beyond it is no place a head can be.
const AXIS_LIMIT: f64 = 1e4;

/// The largest number any word is read as: ten kilometres of filament as an
/// absolute `E`, far past any spool. A word beyond it is no figure a file sets.
const WORD_LIMIT: f64 = 1e7;

/// The most words one command is read as; G-code commands carry a handful.
const WORD_COUNT: usize = 8;

/// The XY travel below which a move counts as no travel at all.
const TRAVEL_MM: f64 = 1e-6;

/// The type label naming the slicer's own start and end G-code.
const NOT_THE_PART: &str = "Custom";

/// What `M106` sets the fan to with no `S` word, and what full speed is.
const FAN_FULL: f64 = 255.0;

/// The fan number a Prusa firmware's chamber fans answer to.
const CHAMBER_FAN: f64 = 3.0;

/// The longest chord an arc's toolpath is cut into, in millimetres.
const CHORD_MM: f64 = 0.5;

/// How far past a planned change's line a job's file position may stand and
/// still be waiting at it, in bytes.
///
/// `OctoPrint`'s position is the offset after the last line it sent, and it
/// goes on sending the few lines after an `M600` the firmware's command queue
/// takes before the change blocks it: the prime and a handful of moves, a few
/// hundred bytes. Four kilobytes holds every queue a firmware keeps, and a
/// print that has carried on from the change is past it within seconds.
pub const PLANNED_CHANGE_REACH_BYTES: u64 = 4096;

/// The most planned changes one index names; a file planning more is no
/// slicer's colour plan, and its further changes are not recorded.
const CHANGE_LIMIT: usize = 1024;

/// Where the reader stood at one point of the file: what a toolpath read of
/// a layer starts from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Head {
    /// Where the head is in X, Y and Z.
    at: [f64; 3],
    /// The extruder's position.
    e: f64,
    /// What `G90`/`G91` last said.
    axes: Positioning,
    /// What `M82`/`M83` last said.
    extruder: Positioning,
    /// The type being extruded, as a bit of the type table.
    current_type: Option<usize>,
    /// The last `;WIDTH:` read, in millimetres; 0 before any.
    width_mm: f32,
}

/// One layer, from its `;LAYER_CHANGE` to the next.
#[derive(Debug, Clone, PartialEq)]
struct Layer {
    /// The offset of its `;LAYER_CHANGE` line's first byte.
    begins: u64,
    /// The offset just past its `;LAYER_CHANGE` line.
    at: u64,
    /// Where the reader stood just past that line.
    head: Head,
    /// Its height, from the `;Z:` after it.
    z_mm: Option<f64>,
    /// The types any of its moves laid material under, as bits of the index's
    /// type table.
    types: u64,
}

/// A value a file set, and the offset just past the line that set it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mark<T> {
    /// The offset just past the line.
    at: u64,
    /// What it set.
    value: T,
}

/// An object as the reader has seen it so far.
#[derive(Debug, Clone, Default, PartialEq)]
struct ObjectDraft {
    /// The rectangle its material reached: least X, least Y, most X, most Y.
    bounds: Option<[f64; 4]>,
    /// How far its material reached in every outline direction.
    reach: Reach,
}

/// One file's slicer plan, by file position.
#[derive(Debug, Clone, PartialEq)]
pub struct GcodeIndex {
    /// How many bytes were read.
    bytes: u64,
    /// How many lines were read.
    lines: u64,
    /// Every layer, in file order.
    layers: Vec<Layer>,
    /// The extrusion types, in the order the file first names them.
    type_names: Vec<String>,
    /// Whether the file names any extrusion type.
    labelled_types: bool,
    /// The slicer's normal-mode estimates of the minutes left.
    time_left: Vec<Mark<i64>>,
    /// The flow factors the file sets, one meaning one hundred percent.
    flow: Vec<Mark<f64>>,
    /// The part-cooling fan speeds the file sets, in percent.
    fan: Vec<Mark<f64>>,
    /// The nozzle targets the file sets for tool 0, in degrees Celsius.
    nozzle: Vec<Mark<f64>>,
    /// The speeds the file's own `M220 S<percent>` lines set, in percent, up
    /// to [`CHAMBER_COMMAND_LIMIT`] of them.
    speeds: Vec<f64>,
    /// Every object the file labels and lays material for, by its number.
    objects: Vec<BedArea>,
    /// Whether the file labels any object.
    labelled_objects: bool,
    /// Each object's outline, in the order of `objects`; one over all the
    /// part's extrusion when the file labels none.
    outlines: Vec<ObjectOutline>,
    /// Where each labelled object's block starts — the offset just past its
    /// `M486 S<n>` — and the outline it lays, in file order.
    blocks: Vec<(u64, Option<usize>)>,
    /// The spool the file's bytes were copied to as it was read.
    spool: Option<std::path::PathBuf>,
    /// Every planned change, in file order.
    changes: Vec<ChangeMark>,
    /// The slicer's counts of the minutes to the next change.
    change_minutes: Vec<Mark<i64>>,
    /// The colour the file was sliced to start in, from its config block.
    first_colour: Option<String>,
    /// The net filament the whole file feeds, in millimetres.
    extruded_mm: f64,
    /// The chamber commands the file sends, in file order.
    chamber: Vec<ChamberCommand>,
    /// The file's own input shaping commands, each where it is, up to
    /// [`CHAMBER_COMMAND_LIMIT`] of them.
    shaping: Vec<Mark<InputShaping>>,
}

/// The most chamber commands one file's index keeps: a slice sets its chamber
/// at its start and its end, and a file sending more is not one whose every
/// command is worth holding.
pub const CHAMBER_COMMAND_LIMIT: usize = 64;

/// One planned change as the index holds it.
#[derive(Debug, Clone, PartialEq)]
struct ChangeMark {
    /// What a client is told of it.
    change: PlannedChange,
    /// The offset just past its line.
    at: u64,
    /// The net filament the file had fed before it, in millimetres.
    fed_before_mm: f64,
}

/// What a file set one adjustable to, as of a file position: the value, and
/// the offset just past the line that set it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SetInFile {
    /// What it set.
    pub value: f64,
    /// The offset just past the line that set it.
    pub at: u64,
}

impl GcodeIndex {
    /// How many bytes the index was built from.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// How many lines the index was built from.
    #[must_use]
    pub const fn lines(&self) -> u64 {
        self.lines
    }

    /// How many layers the file plans.
    #[must_use]
    pub const fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// How many entries the index holds: layers, time marks, flow and fan
    /// settings, and objects.
    #[must_use]
    pub const fn entries(&self) -> usize {
        self.layers.len()
            + self.time_left.len()
            + self.flow.len()
            + self.fan.len()
            + self.nozzle.len()
            + self.objects.len()
            + self.changes.len()
            + self.change_minutes.len()
    }

    /// How many bytes the index itself holds on the heap and inline, which is
    /// what keeping it in memory for a print costs.
    #[must_use]
    pub fn resident_bytes(&self) -> usize {
        let names: usize = self.type_names.iter().map(String::capacity).sum();
        core::mem::size_of::<Self>()
            + self.layers.capacity() * core::mem::size_of::<Layer>()
            + self.type_names.capacity() * core::mem::size_of::<String>()
            + names
            + self.time_left.capacity() * core::mem::size_of::<Mark<i64>>()
            + self.flow.capacity() * core::mem::size_of::<Mark<f64>>()
            + self.fan.capacity() * core::mem::size_of::<Mark<f64>>()
            + self.nozzle.capacity() * core::mem::size_of::<Mark<f64>>()
            + self.speeds.capacity() * core::mem::size_of::<f64>()
            + self.objects.capacity() * core::mem::size_of::<BedArea>()
            + self.outlines.capacity() * core::mem::size_of::<ObjectOutline>()
            + self
                .outlines
                .iter()
                .map(|outline| outline.hull_mm.capacity() * core::mem::size_of::<[f32; 2]>())
                .sum::<usize>()
            + self.blocks.capacity() * core::mem::size_of::<(u64, Option<usize>)>()
            + self.changes.capacity() * core::mem::size_of::<ChangeMark>()
            + self
                .changes
                .iter()
                .filter_map(|mark| mark.change.color.as_ref())
                .map(String::capacity)
                .sum::<usize>()
            + self.change_minutes.capacity() * core::mem::size_of::<Mark<i64>>()
            + self.first_colour.as_ref().map_or(0, String::capacity)
            + self.chamber.capacity() * core::mem::size_of::<ChamberCommand>()
            + self.shaping.capacity() * core::mem::size_of::<Mark<InputShaping>>()
    }

    /// Every chamber command the file sends, in file order: its targets and
    /// its fan modes, up to [`CHAMBER_COMMAND_LIMIT`] of them.
    #[must_use]
    pub fn chamber_commands(&self) -> &[ChamberCommand] {
        &self.chamber
    }

    /// Every change the file plans, in file order: none for a file that plans
    /// none.
    #[must_use]
    pub fn planned_changes(&self) -> Vec<PlannedChange> {
        self.changes
            .iter()
            .map(|mark| mark.change.clone())
            .collect()
    }

    /// One planned change, by its index.
    #[must_use]
    pub fn planned_change(&self, index: u32) -> Option<&PlannedChange> {
        self.changes
            .iter()
            .map(|mark| &mark.change)
            .find(|change| change.index == index)
    }

    /// The stretches of the file between its planned changes, each with its
    /// colour and the filament it feeds: none for a file that plans no change.
    #[must_use]
    pub fn planned_segments(&self) -> Vec<PlannedSegment> {
        if self.changes.is_empty() {
            return Vec::new();
        }
        // Segment n runs from change n-1 (or the start) to change n (or the
        // end), in the colour that change (or the file's start) loaded.
        let colours = core::iter::once(&self.first_colour)
            .chain(self.changes.iter().map(|mark| &mark.change.color));
        let fed = core::iter::once(0.0)
            .chain(self.changes.iter().map(|mark| mark.fed_before_mm))
            .zip(
                self.changes
                    .iter()
                    .map(|mark| mark.fed_before_mm)
                    .chain(core::iter::once(self.extruded_mm)),
            );
        let segments: Vec<PlannedSegment> = (0_u32..)
            .zip(colours.zip(fed))
            .map(|(segment, (colour, (from, to)))| PlannedSegment {
                segment,
                color: colour.clone(),
                filament_mm: millimetres(to - from),
            })
            .collect();
        segments
    }

    /// The planned change a job standing at a file position is waiting at: the
    /// last one whose line it has reached, when it is no further than
    /// [`PLANNED_CHANGE_REACH_BYTES`] past it.
    #[must_use]
    pub fn change_waiting_at(&self, file_position_bytes: u64) -> Option<&PlannedChange> {
        self.changes
            .iter()
            .rev()
            .map(|mark| &mark.change)
            .find(|change| change.offset_bytes <= file_position_bytes)
            .filter(|change| waits_at(change, file_position_bytes))
    }

    /// How many planned changes a file position has read the line of.
    fn changes_read(&self, position: i64) -> usize {
        u64::try_from(position).map_or(0, |position| {
            self.changes.partition_point(|mark| mark.at <= position)
        })
    }

    /// The colour the print should be laying at a file position: the
    /// colour of the stretch the position is in, a planned change counting
    /// from the moment its line is read. Nothing for a file that plans no
    /// change, or a stretch whose colour the file does not name.
    #[must_use]
    pub fn expected_color_at(&self, position: i64) -> Option<String> {
        if self.changes.is_empty() {
            return None;
        }
        match self.changes_read(position).checked_sub(1) {
            None => self.first_colour.clone(),
            Some(last) => self.changes[last].change.color.clone(),
        }
    }

    /// Each object's footprint outline, in [`SlicerPlan::objects`]' order;
    /// one outline over all the part's extrusion when the file labels no
    /// objects, and none when it lays nothing.
    #[must_use]
    pub fn object_outlines(&self) -> &[ObjectOutline] {
        &self.outlines
    }

    /// Which object the printer is laying at a file position, as an index
    /// into [`object_outlines`](Self::object_outlines): the object whose
    /// labelled block holds it, else the last laid before it; 0 for a file
    /// labelling none. Nothing before any object is laid.
    #[must_use]
    pub fn object_at(&self, file_position_bytes: u64) -> Option<usize> {
        if !self.labelled_objects {
            return (!self.outlines.is_empty()).then_some(0);
        }
        let started = self
            .blocks
            .partition_point(|(start, _)| *start <= file_position_bytes);
        self.blocks[..started]
            .iter()
            .rev()
            .find_map(|(_, outline)| *outline)
    }

    /// The layer the printer is laying at a file position.
    #[must_use]
    pub fn layer_at(&self, file_position_bytes: u64) -> Option<LayerRef> {
        self.layers
            .iter()
            .rposition(|layer| layer.at <= file_position_bytes)
            .map(LayerRef)
    }

    /// One layer's height, when the file states it.
    #[must_use]
    pub fn layer_z_mm(&self, layer: LayerRef) -> Option<f64> {
        self.layers.get(layer.0).and_then(|held| held.z_mm)
    }

    /// Whether a layer lays object extrusion, which the planned-geometry
    /// contract defines as anything but supports: skirt, brim and unlabelled
    /// moves count, because the first layer's brim is part of what the
    /// alignment check matches.
    fn lays_object(&self, layer: &Layer) -> bool {
        layer.types & !self.type_bits(&SUPPORTS) != 0
    }

    /// The nearest layer at or below one that lays the part rather than its
    /// supports alone, so a support-only layer still shows the part.
    #[must_use]
    pub fn object_layer_at_or_below(&self, layer: LayerRef) -> Option<LayerRef> {
        let held = self.layers.get(..=layer.0)?;
        held.iter()
            .rposition(|layer| self.lays_object(layer))
            .map(LayerRef)
    }

    /// The first layer laying the part, and the file position at which it
    /// ends: the first byte of the next layer's `;LAYER_CHANGE`.
    #[must_use]
    pub fn first_object_layer(&self) -> Option<(LayerRef, u64)> {
        let first = self
            .layers
            .iter()
            .position(|layer| self.lays_object(layer))?;
        Some((LayerRef(first), self.layer_end(first)))
    }

    /// Where a layer's bytes end.
    fn layer_end(&self, index: usize) -> u64 {
        self.layers
            .get(index + 1)
            .map_or(self.bytes, |next| next.begins)
    }

    /// One layer's planned toolpath, read from that layer's byte range of the
    /// print's spool and never from a fresh read of the printer's file.
    ///
    /// # Errors
    ///
    /// [`SpoolError::NoSpool`] for an index built with no spool,
    /// [`SpoolError::UnknownLayer`] for a layer not this index's, and
    /// [`SpoolError::Io`] when the spool cannot be read to the layer's end.
    pub fn layer_toolpath(&self, layer: LayerRef) -> Result<LayerToolpath, SpoolError> {
        use std::io::{Read as _, Seek as _, SeekFrom};

        let held = self.layers.get(layer.0).ok_or(SpoolError::UnknownLayer)?;
        let path = self.spool.as_ref().ok_or(SpoolError::NoSpool)?;
        let io = |error: std::io::Error| SpoolError::Io {
            detail: error.to_string(),
        };
        let length =
            usize::try_from(self.layer_end(layer.0).saturating_sub(held.at)).map_err(|_| {
                SpoolError::Io {
                    detail: "a layer too long to hold".to_owned(),
                }
            })?;
        let mut file = std::fs::File::open(path).map_err(io)?;
        file.seek(SeekFrom::Start(held.at)).map_err(io)?;
        let mut bytes = vec![0; length];
        file.read_exact(&mut bytes).map_err(io)?;
        let mut builder = IndexBuilder::reading_layer(self.type_names.clone(), held.head, held.at);
        let _ = builder.take(&bytes);
        if !builder.line.is_empty() {
            builder.end_line();
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a layer height is a few hundred millimetres at most"
        )]
        let z_mm = held.z_mm.unwrap_or(0.0) as f32;
        Ok(LayerToolpath {
            z_mm,
            segments: builder.collected.unwrap_or_default(),
        })
    }

    /// Where the plan has the nozzle in X and Y, in bed millimetres, once the
    /// file has been read up to `file_position_bytes`: the last place a whole
    /// line moved it to, read from the layer's byte range of the print's
    /// spool. Nothing before the file's first layer.
    ///
    /// # Errors
    ///
    /// As [`layer_toolpath`](Self::layer_toolpath)'s, for the layer holding the
    /// position.
    pub fn planned_head_at(
        &self,
        file_position_bytes: u64,
    ) -> Result<Option<[f64; 2]>, SpoolError> {
        Ok(self
            .planned_heads_before(file_position_bytes, 0)?
            .map(|trail| trail.last))
    }

    /// Where the plan has had the nozzle over the last `moves` moves a job at
    /// `file_position_bytes` has sent, in bed millimetres, oldest first, and
    /// where it stands after them: what a printer still working through its
    /// queue of moves can be anywhere along. Read from the layer's byte range
    /// of the print's spool, from the layer's start at the earliest. Nothing
    /// before the file's first layer.
    ///
    /// # Errors
    ///
    /// As [`layer_toolpath`](Self::layer_toolpath)'s, for the layer holding the
    /// position.
    pub fn planned_heads_before(
        &self,
        file_position_bytes: u64,
        moves: usize,
    ) -> Result<Option<PlannedHeads>, SpoolError> {
        use std::io::{Read as _, Seek as _, SeekFrom};

        let Some(layer) = self.layer_at(file_position_bytes) else {
            return Ok(None);
        };
        let held = &self.layers[layer.0];
        let path = self.spool.as_ref().ok_or(SpoolError::NoSpool)?;
        let io = |error: std::io::Error| SpoolError::Io {
            detail: error.to_string(),
        };
        let end = file_position_bytes.min(self.layer_end(layer.0));
        let length = usize::try_from(end.saturating_sub(held.at)).map_err(|_| SpoolError::Io {
            detail: "a layer too long to hold".to_owned(),
        })?;
        let mut file = std::fs::File::open(path).map_err(io)?;
        file.seek(SeekFrom::Start(held.at)).map_err(io)?;
        let mut bytes = vec![0; length];
        file.read_exact(&mut bytes).map_err(io)?;
        let mut builder = IndexBuilder::reading_layer(self.type_names.clone(), held.head, held.at);
        builder.trail = Some(vec![[held.head.at[0], held.head.at[1]]]);
        // A line the position stops inside is one the printer has not
        // finished, so only whole lines move the head.
        let _ = builder.take(&bytes);
        let [x, y, _] = builder.at;
        let mut trail = builder.trail.unwrap_or_default();
        let keep = trail.len().saturating_sub(moves.saturating_add(1));
        trail.drain(..keep);
        Ok(Some(PlannedHeads {
            last: [x, y],
            trail,
        }))
    }

    /// The most extrusion types any one layer lays material under, and the
    /// file position just past that layer's `;LAYER_CHANGE`: where the plan
    /// names the most.
    #[must_use]
    pub fn busiest_layer(&self) -> Option<(usize, i64)> {
        self.layers
            .iter()
            .map(|layer| {
                (
                    usize::try_from(layer.types.count_ones()).unwrap_or(usize::MAX),
                    i64::try_from(layer.at).unwrap_or(i64::MAX),
                )
            })
            .reduce(|best, next| if next.0 > best.0 { next } else { best })
    }

    /// What a check is told of the layer a job at `file_position_bytes`
    /// stands in, given that layer's toolpath: nothing before the file's
    /// first layer.
    #[must_use]
    pub fn layer_facts(
        &self,
        file_position_bytes: u64,
        toolpath: &LayerToolpath,
    ) -> Option<LayerFacts> {
        let layer = self.layer_at(file_position_bytes)?;
        let number = layer.0 + 1;
        let position = i64::try_from(file_position_bytes).unwrap_or(i64::MAX);
        // A file planning no change names only the colour it was sliced in,
        // which says nothing of the spool loaded: none is expected then, as
        // the context's `expected_colour` is absent.
        let expected_colour = self.expected_color_at(position);
        let fact = |mark: &ChangeMark, just_made: bool| ChangeFact {
            just_made,
            number: mark.change.index.saturating_add(1),
            colour_change: mark.change.kind == PlannedChangeKind::ColorChange,
            layer: mark.change.layer,
            z_mm: mark.change.z_mm,
            colour: mark.change.color.clone(),
        };
        let read = self.changes_read(position);
        let just_made = read
            .checked_sub(1)
            .map(|last| &self.changes[last])
            .filter(|mark| usize::try_from(mark.change.layer).ok() == Some(number))
            .map(|mark| fact(mark, true));
        let change = just_made.or_else(|| self.changes.get(read).map(|mark| fact(mark, false)));
        Some(LayerFacts {
            number,
            count: self.layers.len(),
            z_mm: self
                .layer_z_mm(layer)
                .unwrap_or_else(|| f64::from(toolpath.z_mm)),
            expected_colour,
            change,
            progress: toolpath.progress(file_position_bytes),
        })
    }

    /// The flow factor the file had set by a position, when it had set one.
    #[must_use]
    pub fn flow_at(&self, position: i64) -> Option<SetInFile> {
        last_at(&self.flow, position).map(|mark| SetInFile {
            value: mark.value,
            at: mark.at,
        })
    }

    /// The part-cooling fan speed the file had set by a position, in percent,
    /// when it had set one.
    #[must_use]
    pub fn fan_at(&self, position: i64) -> Option<SetInFile> {
        last_at(&self.fan, position).map(|mark| SetInFile {
            value: mark.value,
            at: mark.at,
        })
    }

    /// The nozzle target the file had set for tool 0 by a position, in
    /// degrees Celsius, when it had set one: the target in force where the
    /// print is, which a target the file sets further on does not move until
    /// the print reaches its line.
    #[must_use]
    pub fn nozzle_at(&self, position: i64) -> Option<SetInFile> {
        last_at(&self.nozzle, position).map(|mark| SetInFile {
            value: mark.value,
            at: mark.at,
        })
    }

    /// How many of the file's own lines set the speed to `percent`.
    #[must_use]
    pub fn speed_lines(&self, percent: f64) -> usize {
        self.speeds
            .iter()
            .filter(|speed| (*speed - percent).abs() < 0.5)
            .count()
    }

    /// How many of the file's own lines set the flow to `percent`.
    #[must_use]
    pub fn flow_lines(&self, percent: f64) -> usize {
        self.flow
            .iter()
            .filter(|mark| (mark.value * 100.0 - percent).abs() < 0.5)
            .count()
    }

    /// How many of the file's own lines set tool 0's nozzle target to
    /// `target_c`.
    #[must_use]
    pub fn nozzle_lines(&self, target_c: f64) -> usize {
        self.nozzle
            .iter()
            .filter(|mark| (mark.value - target_c).abs() < 0.5)
            .count()
    }

    /// The input shaping the file's own lines had set by a position. Each
    /// command sets only the values it gives, as the firmware takes it: one
    /// naming an axis sets them on that axis, and one naming none on both,
    /// keeping whatever an earlier command gave the rest. Answered as one
    /// command with no axis when both axes hold the same, and otherwise one
    /// per axis set, X first. Empty when the file sets none by there.
    #[must_use]
    pub fn input_shaping_at(&self, position: i64) -> Vec<InputShaping> {
        let mut x: Option<InputShaping> = None;
        let mut y: Option<InputShaping> = None;
        for mark in &self.shaping {
            if i64::try_from(mark.at).unwrap_or(i64::MAX) > position {
                break;
            }
            let given = mark.value;
            let set = |held: Option<InputShaping>, axis: ShapedAxis| {
                let held = held.unwrap_or(InputShaping {
                    axis: Some(axis),
                    shaper: None,
                    frequency_hz: None,
                    damping: None,
                });
                Some(InputShaping {
                    axis: Some(axis),
                    shaper: given.shaper.or(held.shaper),
                    frequency_hz: given.frequency_hz.or(held.frequency_hz),
                    damping: given.damping.or(held.damping),
                })
            };
            match given.axis {
                Some(ShapedAxis::X) => x = set(x, ShapedAxis::X),
                Some(ShapedAxis::Y) => y = set(y, ShapedAxis::Y),
                None => {
                    x = set(x, ShapedAxis::X);
                    y = set(y, ShapedAxis::Y);
                }
            }
        }
        match (x, y) {
            (Some(x), Some(y))
                if InputShaping { axis: None, ..x } == InputShaping { axis: None, ..y } =>
            {
                vec![InputShaping { axis: None, ..x }]
            }
            (x, y) => x.into_iter().chain(y).collect(),
        }
    }

    /// Whether the file's own lines set the speed to `percent` anywhere: how a
    /// speed the host shows going out is told to be the file's.
    #[must_use]
    pub fn sets_speed(&self, percent: f64) -> bool {
        self.speeds
            .iter()
            .any(|speed| (speed - percent).abs() < 0.5)
    }

    /// The slicer's plan at one file position, with no change made through
    /// this program beside what the file set.
    #[must_use]
    pub fn plan_at(&self, position: i64) -> SlicerPlan {
        self.plan_with(position, None, None)
    }

    /// The slicer's plan at one file position, with the flow factor and fan
    /// speed changed through this program since the file last set each, when
    /// there was such a change.
    #[must_use]
    pub fn plan_with(
        &self,
        position: i64,
        flow_changed: Option<f64>,
        fan_changed: Option<f64>,
    ) -> SlicerPlan {
        let mut unknown = Vec::new();
        let layer_index = self
            .layers
            .iter()
            .rposition(|layer| reached(layer.at, position));
        let final_z_mm = self.layers.last().and_then(|layer| layer.z_mm);
        if self.layers.is_empty() {
            unknown.push(PlanFact::Layer);
        }
        if final_z_mm.is_none() {
            unknown.push(PlanFact::FinalZ);
        }
        if !self.labelled_types {
            unknown.push(PlanFact::Types);
        }
        let types = layer_index.map_or_else(Vec::new, |index| {
            let bits = self.layers[index].types;
            self.type_names
                .iter()
                .enumerate()
                .filter(|(bit, _)| bits & (1 << bit) != 0)
                .map(|(_, name)| name.clone())
                .collect()
        });
        let minutes_left = last_at(&self.time_left, position).map(|mark| mark.value);
        if minutes_left.is_none() {
            unknown.push(PlanFact::MinutesLeft);
        }
        let flow_factor = set_value(
            self.flow_at(position).map(|set| set.value),
            flow_changed,
            PlanFact::FlowFactor,
            &mut unknown,
        );
        let fan_percent = set_value(
            self.fan_at(position).map(|set| set.value),
            fan_changed,
            PlanFact::FanPercent,
            &mut unknown,
        );
        if !self.labelled_objects {
            unknown.push(PlanFact::Objects);
        }
        unknown.sort_unstable();
        let in_force =
            |set: &Option<SetValue>| set.as_ref().and_then(|set| set.changed.or(set.file));
        let mut at_odds = Vec::new();
        if let Some(index) = layer_index {
            let shown = self.layers[index.saturating_sub(LAYERS_SHOWN_BELOW)..=index]
                .iter()
                .fold(0, |bits, layer| bits | layer.types);
            if in_force(&fan_percent).is_some_and(|fan| fan <= 0.0)
                && shown & self.type_bits(&OVER_AIR) != 0
            {
                at_odds.push(PlanMismatch::FanOffOverBridges);
            }
            if in_force(&flow_factor).is_some_and(|flow| flow < FLOW_WELL_UNDER_ONE)
                && self.layers[index].types & self.type_bits(&WALLS) != 0
            {
                at_odds.push(PlanMismatch::FlowLowOverWalls);
            }
        }
        let next_change = self
            .changes
            .get(self.changes_read(position))
            .map(|mark| mark.change.clone());
        let minutes_to_next_change = next_change
            .as_ref()
            .and_then(|_| last_at(&self.change_minutes, position))
            .map(|mark| mark.value);
        SlicerPlan {
            expected_color: self.expected_color_at(position),
            next_change,
            minutes_to_next_change,
            change_waiting: None,
            layer: layer_index.map(|index| index + 1),
            z_mm: layer_index.and_then(|index| self.layers[index].z_mm),
            final_z_mm,
            types,
            minutes_left,
            flow_factor,
            fan_percent,
            object_count: self.labelled_objects.then_some(self.objects.len()),
            objects: self.objects.clone(),
            rise: None,
            at_odds,
            unknown,
        }
    }

    /// The bits of the type table the named types hold, those the file names.
    fn type_bits(&self, names: &[&str]) -> u64 {
        self.type_names
            .iter()
            .enumerate()
            .filter(|(_, name)| names.contains(&name.as_str()))
            .fold(0, |bits, (bit, _)| bits | (1 << bit))
    }

    /// The height the parts themselves have gained between two positions, in
    /// millimetres to a tenth: each layer after the earlier one's, up to the
    /// later one's, that lays anything but supports adds its rise over the
    /// part's top so far, and a layer laying supports alone adds nothing,
    /// because nothing a camera watches grows there — so a support layer
    /// slicer-interleaved between two of the part's is not the floor the next
    /// one rises from. Nothing where a position has no
    /// layer with a height.
    #[must_use]
    pub fn risen_since(&self, earlier: i64, now: i64) -> Option<f64> {
        self.height_and_rise_since(earlier, now)
            .map(|[_, risen]| risen)
    }

    /// The part's own top at an earlier position and the height it gains from
    /// there to a later one, each in millimetres to a tenth, as
    /// [`risen_since`](Self::risen_since) counts the gain.
    #[must_use]
    pub fn height_and_rise_since(&self, earlier: i64, now: i64) -> Option<[f64; 2]> {
        let at = |position| {
            self.layers
                .iter()
                .rposition(|layer| reached(layer.at, position))
                .filter(|index| self.layers[*index].z_mm.is_some())
        };
        let (then, now) = (at(earlier)?, at(now)?);
        let supports = self.type_bits(&SUPPORTS);
        let lays_the_part = |layer: &&Layer| layer.types & !supports != 0;
        // The part's own top as of the earlier position: the last layer up to
        // it that laid the part, or that position's own layer before any did.
        let mut top = self.layers[..=then]
            .iter()
            .rev()
            .filter(lays_the_part)
            .find_map(|layer| layer.z_mm)
            .or(self.layers[then].z_mm)?;
        let height = top;
        let mut risen = 0.0;
        for layer in self
            .layers
            .iter()
            .take(now + 1)
            .skip(then + 1)
            .filter(lays_the_part)
        {
            let Some(z) = layer.z_mm else { continue };
            risen += (z - top).max(0.0);
            top = top.max(z);
        }
        let tenth = |mm: f64| (mm * 10.0).round() / 10.0;
        Some([tenth(height), tenth(risen)])
    }
}

/// One adjustable as the file set it and as this program changed it since,
/// recording the fact as unknown when the file had set nothing.
fn set_value(
    file: Option<f64>,
    changed: Option<f64>,
    fact: PlanFact,
    unknown: &mut Vec<PlanFact>,
) -> Option<SetValue> {
    if file.is_none() {
        unknown.push(fact);
    }
    (file.is_some() || changed.is_some()).then_some(SetValue { file, changed })
}

/// Whether a job at a file position is waiting at one planned change.
const fn waits_at(change: &PlannedChange, position: u64) -> bool {
    position >= change.offset_bytes && position - change.offset_bytes <= PLANNED_CHANGE_REACH_BYTES
}

/// A length of filament to the nearest thousandth of a millimetre.
fn millimetres(length: f64) -> f64 {
    (length.max(0.0) * 1000.0).round() / 1000.0
}

/// Whether a line ending at `at` lies wholly before `position`.
fn reached(at: u64, position: i64) -> bool {
    u64::try_from(position).is_ok_and(|position| at <= position)
}

/// The last mark a position has reached.
fn last_at<T: Copy>(marks: &[Mark<T>], position: i64) -> Option<Mark<T>> {
    let Ok(position) = u64::try_from(position) else {
        return None;
    };
    let reached = marks.partition_point(|mark| mark.at <= position);
    reached.checked_sub(1).map(|index| marks[index])
}

/// One adjustable as the print's file set it at the current position, and as
/// a change made through this program since then left it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SetValue {
    /// What the file's own commands set it to, by the current position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<f64>,
    /// What the latest change made through this program set it to, when one
    /// was made after the file last set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<f64>,
}

/// The bed area one object of the print covers: the rectangle
/// `[x_min, y_min, x_max, y_max]` its material reaches, in whole millimetres —
/// each edge read to the nearest tenth, then each least edge rounded down and
/// each most edge up, so that it holds every move laying that object down.
pub type BedArea = [i64; 4];

/// How far the plan has risen since one earlier frame of this print that was
/// seen: the height a camera should show the parts to have gained since then.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct Rise {
    /// When that earlier frame was captured: the newest frame at least half
    /// an hour old that a check of this print — a periodic observation or an
    /// alert — or a look at it was given, as that check or look states its
    /// capture time.
    pub since: Timestamp,
    /// Two heights of the print's highest point, in millimetres: the first
    /// is where the plan had it when that frame was captured, the second how
    /// far it should have risen since — the rise of every layer since that
    /// lays anything but supports. They are the plate's, not every part's: a
    /// part the plan has finished does not grow with it.
    pub mm: [f64; 2],
}

impl Rise {
    /// The rise and the height it is measured from, each named, in one line.
    #[must_use]
    pub fn in_short(&self) -> String {
        let [from, risen] = self.mm;
        format!("{risen:.1} mm since the frame at Z {from:.1}")
    }
}

/// Declare every field of an object whose value may be null required — and
/// of each object written inline as one of its fields, as an enum variant's
/// body is — so such a field is always sent, its null meaning what its
/// description says, rather than left out.
///
/// The derive reads an `Option` as a field that may be absent, and its own
/// `required` attribute drops the null with the absence; this keeps the null.
pub(crate) fn null_is_sent(schema: &mut printobserver_types::schemars::Schema) {
    use printobserver_types::serde_json::Value;
    if let Some(Value::Object(properties)) = schema.get_mut("properties") {
        for property in properties.values_mut() {
            if property.get("properties").is_some()
                && let Ok(inline) =
                    printobserver_types::schemars::Schema::try_from(core::mem::take(property))
            {
                let mut inline = inline;
                null_is_sent(&mut inline);
                *property = inline.to_value();
            }
        }
    }
    let nullable = |property: &Value| match property.get("type") {
        Some(Value::Array(types)) => types.iter().any(|named| named == "null"),
        _ => property
            .get("anyOf")
            .and_then(Value::as_array)
            .is_some_and(|arms| {
                arms.iter()
                    .any(|arm| arm.get("type") == Some(&Value::from("null")))
            }),
    };
    let sent: Vec<Value> = schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|properties| {
            properties
                .iter()
                .filter(|(_, property)| nullable(property))
                .map(|(name, _)| Value::from(name.as_str()))
                .collect()
        })
        .unwrap_or_default();
    if sent.is_empty() {
        return;
    }
    let required = schema
        .ensure_object()
        .entry("required")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(required) = required {
        for name in sent {
            if !required.contains(&name) {
                required.push(name);
            }
        }
    }
}

/// Where the plan has had the nozzle over a job's last moves sent.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedHeads {
    /// Where the last whole line sent left it.
    pub last: [f64; 2],
    /// Where it stood before each of those moves and after the last, oldest
    /// first: at most one more point than the moves asked for.
    pub trail: Vec<[f64; 2]>,
}

/// What a planned change stops the print for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum PlannedChangeKind {
    /// An `M600`: the firmware stops so a person can load the next colour.
    ColorChange,
    /// An `M601`: the firmware pauses until a person resumes it.
    Pause,
}

/// One stop the print's own G-code plans: an `M600` colour change or an
/// `M601` pause, where the firmware waits for a person.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars", transform = null_is_sent)]
pub struct PlannedChange {
    /// Its place among the file's changes, counting from 0 in file order.
    pub index: u32,
    /// What it stops the print for.
    pub kind: PlannedChangeKind,
    /// The byte offset of the first byte of its `M600` or `M601` line.
    pub offset_bytes: u64,
    /// The first layer printed after it, counting the first as 1: the layer
    /// whose `;Z:` is the change's height.
    pub layer: u32,
    /// That layer's height, in millimetres.
    pub z_mm: f64,
    /// The colour loaded at it, as `#RRGGBB` in upper case, from the
    /// `;COLOR_CHANGE,T<n>,#RRGGBB` line just before its `M600`; null for an
    /// `M601`, and for an `M600` with no such line.
    pub color: Option<String>,
}

impl PlannedChange {
    /// The change named whole, as a person reads it and an agent is to quote
    /// it: `planned colour change 2, at layer 40, to #000000`, numbered from 1
    /// in file order. Its number, layer and colour are one phrase so an answer
    /// never pairs the number with another layer: replayed, an agent given
    /// them apart named the second change of the two-colour print `at layer
    /// 45`, the layer then printing.
    #[must_use]
    pub fn named(&self) -> String {
        let number = self.index.saturating_add(1);
        match self.kind {
            PlannedChangeKind::ColorChange => format!(
                "planned colour change {number}, at layer {}, to {}",
                self.layer,
                self.color
                    .as_deref()
                    .unwrap_or("a colour the file does not name")
            ),
            PlannedChangeKind::Pause => {
                format!("planned pause {number}, at layer {}", self.layer)
            }
        }
    }
}

/// One stretch of the print between its planned changes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars", transform = null_is_sent)]
pub struct PlannedSegment {
    /// Its number: segment 0 runs from the file's start to change 0, and
    /// segment n from change n-1 to change n, or to the file's end.
    pub segment: u32,
    /// Its colour as `#RRGGBB`: segment 0's the file's `filament_colour`, every
    /// later one its change's; null where the file names none.
    pub color: Option<String>,
    /// The filament it feeds, in millimetres: the net of its extrusion moves.
    pub filament_mm: f64,
}

/// A print's planned changes as the status read answers them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars", transform = null_is_sent)]
pub struct PlannedChanges {
    /// Every change the file plans, in file order.
    pub changes: Vec<PlannedChange>,
    /// The stretches between them, in file order.
    pub segments: Vec<PlannedSegment>,
    /// The index of the change the printer is waiting at now; null when it is
    /// waiting at none.
    pub waiting: Option<u32>,
    /// The colour expected at the job's current position, as `#RRGGBB`; null
    /// when the file names none there or the position is unknown.
    pub expected_color: Option<String>,
}

impl Sample for PlannedChange {
    fn sample_full() -> Self {
        Self {
            index: 0,
            kind: PlannedChangeKind::ColorChange,
            offset_bytes: 48_213,
            layer: 12,
            z_mm: 2.4,
            color: Some("#FF0000".to_owned()),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            index: 1,
            kind: PlannedChangeKind::Pause,
            offset_bytes: 96_410,
            layer: 24,
            z_mm: 4.8,
            color: None,
        }]
    }
}

impl Sample for PlannedSegment {
    fn sample_full() -> Self {
        Self {
            segment: 1,
            color: Some("#FF0000".to_owned()),
            filament_mm: 812.4,
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            segment: 0,
            color: None,
            filament_mm: 0.0,
        }]
    }
}

impl Sample for PlannedChanges {
    fn sample_full() -> Self {
        Self {
            changes: vec![PlannedChange::sample_full()],
            segments: vec![
                PlannedSegment {
                    segment: 0,
                    color: Some("#FFFFFF".to_owned()),
                    filament_mm: 301.7,
                },
                PlannedSegment::sample_full(),
            ],
            waiting: Some(0),
            expected_color: Some("#FF0000".to_owned()),
        }
    }

    fn sample_alternates() -> Vec<Self> {
        vec![Self {
            waiting: None,
            expected_color: None,
            ..Self::sample_full()
        }]
    }
}

/// A setting in force that the plan at this height says is wrong for what is
/// being laid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum PlanMismatch {
    /// The part-cooling fan is off while the current layer or the few below
    /// it, which a frame shows, bridge or overhang.
    FanOffOverBridges,
    /// The flow factor is well under one while the current layer lays walls.
    FlowLowOverWalls,
}

/// A fact of the plan the print's file does not state.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(crate = "printobserver_types::serde", rename_all = "snake_case")]
#[schemars(crate = "printobserver_types::schemars")]
pub enum PlanFact {
    /// The file marks no layers.
    Layer,
    /// The file states no final height.
    FinalZ,
    /// The file labels no extrusion types.
    Types,
    /// The file carries no estimate of the time left, by the current position.
    MinutesLeft,
    /// The file sets no flow factor, by the current position.
    FlowFactor,
    /// The file sets no part-cooling fan speed, by the current position.
    FanPercent,
    /// The file labels no objects.
    Objects,
    /// No frame of this print is half an hour old with a position to rise
    /// from, so how far the parts should have grown is not known, and no
    /// growth can be judged from frames closer together.
    Rise,
}

/// What the slicer planned at the print's current file position: the shape
/// and place of what should be printing, read from the print's own G-code.
///
/// These are the slicer's plan rather than an observation: a feature named
/// here is part of the design at this height, and nothing here says how well
/// it printed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(crate = "printobserver_types::serde", deny_unknown_fields)]
#[schemars(crate = "printobserver_types::schemars")]
pub struct SlicerPlan {
    /// The colour the print should be laying at the current position, as
    /// `#RRGGBB`; absent when the file plans no change or names no colour
    /// there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_color: Option<String>,
    /// The next change the file plans after the current position; absent when
    /// it plans none there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_change: Option<PlannedChange>,
    /// The slicer's own count of the minutes to that change, from the latest
    /// `M73 C` the position has reached; absent when there is no next change
    /// or no count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes_to_next_change: Option<i64>,
    /// The planned change the printer is waiting at now, for a person to
    /// finish; absent when it is waiting at none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_waiting: Option<PlannedChange>,
    /// The layer the print is in, counting the first as 1; absent before the
    /// first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<usize>,
    /// The current layer's height, in millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub z_mm: Option<f64>,
    /// The final layer's height, in millimetres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_z_mm: Option<f64>,
    /// What the current layer lays material as, in the order the file first
    /// names each: `Perimeter`, `Support material`, `Bridge infill`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// The slicer's own estimate of the minutes left, at the current position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes_left: Option<i64>,
    /// The flow factor, one meaning one hundred percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_factor: Option<SetValue>,
    /// The part-cooling fan speed, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_percent: Option<SetValue>,
    /// How many objects the file lays down; absent when it labels none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_count: Option<usize>,
    /// The bed area each object the file lays down covers, unnamed, as
    /// `[x_min, y_min, x_max, y_max]` in whole millimetres, in the order of
    /// the file's object numbers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<BedArea>,
    /// How far the plan has risen since an earlier frame; absent before any
    /// frame is half an hour old.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rise: Option<Rise>,
    /// Each setting in force the plan at this height says is wrong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub at_odds: Vec<PlanMismatch>,
    /// The facts the file does not state, which are therefore unknown rather
    /// than absent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<PlanFact>,
}

impl Sample for SlicerPlan {
    fn sample_full() -> Self {
        Self {
            expected_color: Some("#FF0000".to_owned()),
            next_change: Some(PlannedChange::sample_full()),
            minutes_to_next_change: Some(17),
            change_waiting: Some(PlannedChange::sample_full()),
            layer: Some(12),
            z_mm: Some(2.4),
            types: vec![
                "Perimeter".to_owned(),
                "External perimeter".to_owned(),
                "Support material".to_owned(),
            ],
            final_z_mm: Some(30.0),
            minutes_left: Some(42),
            flow_factor: Some(SetValue {
                file: Some(1.0),
                changed: Some(0.95),
            }),
            fan_percent: Some(SetValue {
                file: Some(100.0),
                changed: None,
            }),
            object_count: Some(1),
            objects: vec![[100, 99, 150, 117]],
            rise: Some(Rise {
                since: Timestamp::sample_full(),
                mm: [7.2, 4.8],
            }),
            at_odds: vec![PlanMismatch::FlowLowOverWalls],
            unknown: vec![PlanFact::Objects],
        }
    }

    fn sample_minimal() -> Self {
        Self {
            expected_color: None,
            next_change: None,
            minutes_to_next_change: None,
            change_waiting: None,
            layer: None,
            z_mm: None,
            final_z_mm: None,
            types: Vec::new(),
            minutes_left: None,
            flow_factor: None,
            fan_percent: None,
            object_count: None,
            objects: Vec::new(),
            rise: None,
            at_odds: Vec::new(),
            unknown: Vec::new(),
        }
    }
}

/// How a coordinate is read: as a place, or as a distance from the last one.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Positioning {
    /// A place: `M82` for `E`, `G90` for the axes. What a firmware starts in.
    #[default]
    Absolute,
    /// A distance: `M83` for `E`, `G91` for the axes.
    Relative,
}

/// Builds a [`GcodeIndex`] from a file streamed into it, a piece at a time,
/// in one pass: the [`GcodeSink`] the printer port's whole-file read feeds.
#[derive(Debug, Default)]
pub struct IndexBuilder {
    /// The line being read, up to [`LINE_LIMIT`].
    line: Vec<u8>,
    /// Whether the line being read has run past [`LINE_LIMIT`].
    overlong: bool,
    /// How many bytes have been read.
    read: u64,
    /// How many lines have been read.
    lines: u64,
    /// Every layer so far.
    layers: Vec<Layer>,
    /// The extrusion types so far.
    type_names: Vec<String>,
    /// Whether any type was named.
    labelled_types: bool,
    /// The type the moves being read extrude, as a bit of the type table.
    current_type: Option<usize>,
    /// The last `;WIDTH:` read, in millimetres; 0 before any.
    width_mm: f32,
    /// The file offset a layer read's bytes start at, which each collected
    /// segment's own offset is counted from.
    read_from: u64,
    /// The time estimates so far.
    time_left: Vec<Mark<i64>>,
    /// The flow factors so far.
    flow: Vec<Mark<f64>>,
    /// The fan speeds so far.
    fan: Vec<Mark<f64>>,
    /// The nozzle targets so far.
    nozzle: Vec<Mark<f64>>,
    /// The speeds so far.
    speeds: Vec<f64>,
    /// Every object labelled so far, in the order first labelled.
    objects: Vec<ObjectDraft>,
    /// Where each object's number is in `objects`.
    object_numbers: BTreeMap<i64, usize>,
    /// The object the moves being read lay material for, by its place in
    /// `objects`.
    current_object: Option<usize>,
    /// Whether any object was labelled.
    labelled_objects: bool,
    /// Where the head is in X, Y and Z.
    at: [f64; 3],
    /// The extruder's position.
    e: f64,
    /// What `G90`/`G91` last said.
    axes: Positioning,
    /// What `M82`/`M83` last said.
    extruder: Positioning,
    /// Where the line being read began.
    line_began: u64,
    /// How far the part's extrusion reached, for a file labelling no object.
    all: Reach,
    /// Where each labelled object's block starts, and its place in
    /// `objects`.
    blocks: Vec<(u64, usize)>,
    /// Where the file's bytes are copied as they are read.
    spool: Option<Spooling>,
    /// The segments of a toolpath read, when this builder is one.
    collected: Option<Vec<ToolpathSegment>>,
    /// Where each move of a head read left the nozzle, in X and Y, when
    /// this builder is one.
    trail: Option<Vec<[f64; 2]>>,
    /// Where the last move an outline reached ended.
    reached_last: Option<[f64; 2]>,
    /// The planned changes so far.
    changes: Vec<ChangeDraft>,
    /// The minutes-to-change counts so far.
    change_minutes: Vec<Mark<i64>>,
    /// The last `;COLOR_CHANGE` read: the line it was on and its colour.
    colour_comment: Option<(u64, String)>,
    /// The config block's first `filament_colour`.
    first_colour: Option<String>,
    /// The net filament fed so far, in millimetres.
    extruded_mm: f64,
    /// How many layers had begun when material was last laid: the layer being
    /// read has laid material when it equals the layers begun.
    laid_in_layers: usize,
    /// The chamber commands so far.
    chamber: Vec<ChamberCommand>,
    /// The file's own input shaping commands, each where it is, up to
    /// [`CHAMBER_COMMAND_LIMIT`] of them.
    shaping: Vec<Mark<InputShaping>>,
}

/// A planned change as the reader has seen it so far: its layer is settled
/// once the file is read.
#[derive(Debug, Clone, PartialEq)]
struct ChangeDraft {
    /// What it stops the print for.
    kind: PlannedChangeKind,
    /// The offset of its line's first byte.
    offset: u64,
    /// The offset just past its line.
    at: u64,
    /// The layer it belongs to, by its place among the layers: the one being
    /// read when it has laid nothing yet, else the next.
    layer: usize,
    /// Its colour, when the line before named one.
    color: Option<String>,
    /// The net filament fed before it.
    fed_before_mm: f64,
}

/// A spool being written.
#[derive(Debug)]
struct Spooling {
    /// The spool file, removed again when any write to it fails.
    path: std::path::PathBuf,
    /// The open file, buffered.
    writer: std::io::BufWriter<std::fs::File>,
    /// Whether a write failed, which leaves no spool.
    failed: bool,
}

impl GcodeSink for IndexBuilder {
    fn take(&mut self, piece: &[u8]) -> ControlFlow<()> {
        // Plain index loops rather than iterator adaptors throughout this
        // reader: it runs over every byte of a print, and is as fast in a
        // build without optimisation as in one with it only written so.
        // A write the filesystem refuses — a full disk — is proved by no test:
        // making one fail needs a filesystem made to fail mid-stream, which no
        // host the suite runs on offers without privileges. What it leads to
        // is the same index with no spool, which
        // `a_spool_that_cannot_be_created_leaves_the_plan_without_toolpaths`
        // proves end to end.
        if let Some(spool) = self.spool.as_mut().filter(|spool| !spool.failed) {
            use std::io::Write as _;
            spool.failed = spool.writer.write_all(piece).is_err();
        }
        let mut start = 0;
        let mut at = 0;
        while at < piece.len() {
            if piece[at] == b'\n' {
                let head = &piece[start..at];
                self.read += u64::try_from(at + 1 - start).unwrap_or(u64::MAX);
                if self.line.is_empty() && !self.overlong {
                    // The whole line is in this piece: read it where it lies.
                    self.lines += 1;
                    if head.len() <= LINE_LIMIT {
                        self.read_line(head);
                    }
                } else {
                    self.hold(head);
                    self.end_line();
                }
                self.line_began = self.read;
                start = at + 1;
            }
            at += 1;
        }
        let rest = &piece[start..];
        self.hold(rest);
        self.read += u64::try_from(rest.len()).unwrap_or(u64::MAX);
        ControlFlow::Continue(())
    }
}

impl IndexBuilder {
    /// A builder that has read nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A builder that has read nothing and copies every byte it is given to
    /// a spool file at `path`, created or truncated now, which the index it
    /// builds reads each layer's toolpath back from.
    ///
    /// # Errors
    ///
    /// The filesystem's own error when the file cannot be created.
    pub fn spooling(path: std::path::PathBuf) -> std::io::Result<Self> {
        let file = std::fs::File::create(&path)?;
        Ok(Self {
            spool: Some(Spooling {
                path,
                writer: std::io::BufWriter::with_capacity(1 << 16, file),
                failed: false,
            }),
            ..Self::default()
        })
    }

    /// A builder reading one layer's bytes from where the reader stood at
    /// its start, collecting its extrusion moves.
    fn reading_layer(type_names: Vec<String>, head: Head, start: u64) -> Self {
        Self {
            type_names,
            labelled_types: true,
            current_type: head.current_type,
            width_mm: head.width_mm,
            read_from: start,
            at: head.at,
            e: head.e,
            axes: head.axes,
            extruder: head.extruder,
            collected: Some(Vec::new()),
            ..Self::default()
        }
    }

    /// The index of everything read, the file's last line counting whether or
    /// not it ended in a newline.
    #[must_use]
    pub fn finish(mut self) -> GcodeIndex {
        if !self.line.is_empty() || self.overlong {
            self.end_line();
        }
        let mut drafts: Vec<Option<ObjectDraft>> = self.objects.into_iter().map(Some).collect();
        let mut objects = Vec::new();
        let mut outlines = Vec::new();
        let mut outline_of = vec![None; drafts.len()];
        for place in self.object_numbers.into_values() {
            let Some(draft) = drafts.get_mut(place).and_then(Option::take) else {
                continue;
            };
            let Some([least_x, least_y, most_x, most_y]) = draft.bounds else {
                continue;
            };
            objects.push([
                whole(tenth(least_x).floor()),
                whole(tenth(least_y).floor()),
                whole(tenth(most_x).ceil()),
                whole(tenth(most_y).ceil()),
            ]);
            outline_of[place] = Some(outlines.len());
            outlines.push(draft.reach.outline().unwrap_or(ObjectOutline {
                hull_mm: Vec::new(),
            }));
        }
        if !self.labelled_objects {
            outlines.extend(self.all.outline());
        }
        let blocks = self
            .blocks
            .into_iter()
            .map(|(start, place)| (start, outline_of.get(place).copied().flatten()))
            .collect();
        let spool = self.spool.and_then(|mut spool| {
            use std::io::Write as _;
            if spool.failed || spool.writer.flush().is_err() {
                drop(spool.writer);
                let _ = std::fs::remove_file(&spool.path);
                return None;
            }
            Some(spool.path)
        });
        let changes = (0_u32..)
            .zip(self.changes)
            .map(|(index, draft)| {
                // A change after the last layer began, laid in it, belongs to
                // that last layer: there is no later one.
                let layer = draft.layer.min(self.layers.len().saturating_sub(1));
                ChangeMark {
                    change: PlannedChange {
                        index,
                        kind: draft.kind,
                        offset_bytes: draft.offset,
                        layer: u32::try_from(layer + 1).unwrap_or(u32::MAX),
                        z_mm: self
                            .layers
                            .get(layer)
                            .and_then(|held| held.z_mm)
                            .unwrap_or(0.0),
                        color: draft.color,
                    },
                    at: draft.at,
                    fed_before_mm: draft.fed_before_mm,
                }
            })
            .collect();
        GcodeIndex {
            bytes: self.read,
            lines: self.lines,
            changes,
            change_minutes: self.change_minutes,
            first_colour: self.first_colour,
            extruded_mm: self.extruded_mm,
            chamber: self.chamber,
            shaping: self.shaping,
            layers: self.layers,
            type_names: self.type_names,
            labelled_types: self.labelled_types,
            time_left: self.time_left,
            flow: self.flow,
            fan: self.fan,
            nozzle: self.nozzle,
            speeds: self.speeds,
            objects,
            labelled_objects: self.labelled_objects,
            outlines,
            blocks,
            spool,
        }
    }

    /// Hold more of the line being read, up to its bound.
    fn hold(&mut self, bytes: &[u8]) {
        if self.overlong {
            return;
        }
        if self.line.len() + bytes.len() > LINE_LIMIT {
            self.overlong = true;
            self.line.clear();
            return;
        }
        self.line.extend_from_slice(bytes);
    }

    /// Read the line held, which ended at the offset read so far.
    fn end_line(&mut self) {
        self.lines += 1;
        let line = core::mem::take(&mut self.line);
        if !self.overlong {
            self.read_line(&line);
        }
        self.overlong = false;
        self.line = line;
        self.line.clear();
    }

    /// Read one whole line, without its newline.
    fn read_line(&mut self, raw: &[u8]) {
        let raw = raw.trim_ascii();
        if let Some(comment) = raw.strip_prefix(b";") {
            if let Ok(comment) = core::str::from_utf8(comment) {
                self.comment(comment.trim_end());
            }
            return;
        }
        // A move is nearly every line of a print, so `G0`–`G3` written as a
        // slicer writes them are read by their own one pass.
        if let [b'G', code @ b'0'..=b'3', b' ', rest @ ..] = raw {
            self.motion(u32::from(code - b'0'), &move_of(rest));
            return;
        }
        let held = words(raw);
        let mut words = held.as_slice();
        // A leading `N<line number>` numbers the line and is no word of it.
        if let Some((Word { letter: b'N', .. }, rest)) = words.split_first() {
            words = rest;
        }
        let Some(first) = words.first() else {
            return;
        };
        let code = if held.numbered {
            held.second_code
        } else {
            held.first_code
        };
        match (char::from(first.letter), code) {
            ('G', Some(code @ 0..=3)) => self.motion(code, &Move::of(&words[1..])),
            ('G', Some(28)) => self.home(&words[1..]),
            ('G', Some(90)) => self.axes = Positioning::Absolute,
            ('G', Some(91)) => self.axes = Positioning::Relative,
            ('G', Some(92)) => self.declare(&words[1..]),
            ('M', Some(82)) => self.extruder = Positioning::Absolute,
            ('M', Some(83)) => self.extruder = Positioning::Relative,
            ('M', Some(73)) => self.estimate(&words[1..]),
            ('M', Some(221)) => self.flow_factor(&words[1..]),
            ('M', Some(code @ (104 | 109))) => self.nozzle_target(code, &words[1..]),
            ('M', Some(220)) => self.speed(&words[1..]),
            ('M', Some(593)) => self.input_shaping(&words[1..]),
            ('M', Some(106)) => self.fan_speed(&words[1..], Fan::Set),
            ('M', Some(107)) => self.fan_speed(&words[1..], Fan::Off),
            ('M', Some(code @ (141 | 191))) => self.chamber_target(code, &words[1..]),
            ('M', Some(486)) => self.object(raw, &words[1..]),
            ('M', Some(600)) => self.planned(PlannedChangeKind::ColorChange),
            ('M', Some(601)) => self.planned(PlannedChangeKind::Pause),
            _ => {}
        }
    }

    /// A comment line: a layer change, a height, or an extrusion type.
    fn comment(&mut self, comment: &str) {
        if comment == "LAYER_CHANGE" {
            self.layers.push(Layer {
                begins: self.line_began,
                head: Head {
                    at: self.at,
                    e: self.e,
                    axes: self.axes,
                    extruder: self.extruder,
                    current_type: self.current_type,
                    width_mm: self.width_mm,
                },
                at: self.read,
                z_mm: None,
                types: 0,
            });
        } else if let Some(z) = comment.strip_prefix("Z:") {
            if let Some(layer) = self.layers.last_mut()
                && layer.z_mm.is_none()
            {
                // A height is a place on the Z axis: no lower than the bed and
                // no further than any machine reaches.
                layer.z_mm = z
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|z| (0.0..=AXIS_LIMIT).contains(z));
            }
        } else if let Some(change) = comment.strip_prefix("COLOR_CHANGE,") {
            // `T<n>,#RRGGBB`: the tool and the colour loaded at the change.
            self.colour_comment = change
                .split(',')
                .nth(1)
                .and_then(colour_of)
                .map(|colour| (self.lines, colour));
        } else if let Some(colours) = comment.trim_start().strip_prefix("filament_colour = ") {
            if self.first_colour.is_none() {
                self.first_colour = colours.split(';').next().and_then(colour_of);
            }
        } else if let Some(width) = comment.strip_prefix("WIDTH:") {
            // A width is a nozzle's few tenths of a millimetre: anything
            // that is not one leaves the last.
            #[expect(
                clippy::cast_possible_truncation,
                reason = "an extrusion width is drawn, not measured"
            )]
            if let Some(width) = width
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|width| (0.0..=AXIS_LIMIT).contains(width))
            {
                self.width_mm = width as f32;
            }
        } else if let Some(name) = comment.strip_prefix("TYPE:") {
            let name = name.trim();
            self.labelled_types = true;
            self.current_type = if name == NOT_THE_PART {
                None
            } else {
                self.intern(name)
            };
        }
    }

    /// The bit of the type table one name is, adding it when there is room.
    fn intern(&mut self, name: &str) -> Option<usize> {
        if let Some(bit) = self.type_names.iter().position(|held| held == name) {
            return Some(bit);
        }
        if self.type_names.len() >= TYPE_LIMIT {
            return None;
        }
        self.type_names.push(name.to_owned());
        Some(self.type_names.len() - 1)
    }

    /// A move: where the head goes, and whether it laid material on the way.
    fn motion(&mut self, code: u32, words: &Move) {
        // Plain statements rather than iterators and closures: this runs for
        // every move of a print.
        let start = self.at;
        let relative = self.axes == Positioning::Relative;
        if let Some(x) = words.x {
            self.place(0, x, relative);
        }
        if let Some(y) = words.y {
            self.place(1, y, relative);
        }
        if let Some(z) = words.z {
            self.place(2, z, relative);
        }
        let mut fed = 0.0;
        if let Some(value) = words.e {
            if relative || self.extruder == Positioning::Relative {
                self.e += value;
                fed = value;
            } else {
                fed = value - self.e;
                self.e = value;
            }
        }
        let travel = (self.at[0] - start[0]).hypot(self.at[1] - start[1]);
        if let Some(trail) = self.trail.as_mut()
            && travel > 0.0
        {
            trail.push([self.at[0], self.at[1]]);
        }
        self.extruded_mm += fed;
        if fed <= 0.0 || (travel <= TRAVEL_MM && code < 2) {
            return;
        }
        self.laid_in_layers = self.layers.len();
        if let (Some(layer), Some(bit)) = (self.layers.last_mut(), self.current_type) {
            layer.types |= 1 << bit;
        }
        let end = self.at;
        let turn = match code {
            2 => Some(Turn::Clockwise),
            3 => Some(Turn::CounterClockwise),
            _ => None,
        };
        let arc = turn.and_then(|turn| arc_of(words, turn, start, end));
        if let Some(collected) = self.collected.as_mut() {
            let kind = self
                .current_type
                .and_then(|bit| self.type_names.get(bit))
                .map_or(ExtrusionKind::Other, |name| ExtrusionKind::of_type(name));
            let laid = Laid {
                kind,
                width_mm: self.width_mm,
                ends_at: self.read_from.saturating_add(self.read),
            };
            collect_segments(collected, laid, start, end, arc);
            return;
        }
        let part_of_plan = !(self.labelled_types && self.current_type.is_none());
        let reach = if let Some(object) = self.current_object {
            let draft = &mut self.objects[object];
            grow(&mut draft.bounds, start[0], start[1]);
            grow(&mut draft.bounds, end[0], end[1]);
            if let Some(turn) = turn {
                for [x, y] in arc_extremes(words, turn, start, end) {
                    grow(&mut draft.bounds, x, y);
                }
            }
            &mut draft.reach
        } else if !self.labelled_objects && part_of_plan {
            &mut self.all
        } else {
            return;
        };
        // A move continuing the last one starts where that one ended, which
        // has been reached already.
        if self.reached_last != Some([start[0], start[1]]) {
            reach.point(start[0], start[1]);
        }
        reach.point(end[0], end[1]);
        self.reached_last = Some([end[0], end[1]]);
        if let Some(arc) = arc {
            reach.arc(arc.centre, arc.radius, arc.base, arc.sweep);
        }
    }

    /// Move one axis to a place, or by a distance, when where it lands is
    /// within reach: a run of distances each within reach can carry the head
    /// past it, and a place beyond it is no place a head can be.
    fn place(&mut self, axis: usize, value: f64, relative: bool) {
        let landed = if relative {
            self.at[axis] + value
        } else {
            value
        };
        if landed.abs() <= AXIS_LIMIT {
            self.at[axis] = landed;
        }
    }

    /// `G28`: the axes it names, or every axis when it names none, go home.
    fn home(&mut self, words: &[Word]) {
        let named: Vec<usize> = ['X', 'Y', 'Z']
            .into_iter()
            .enumerate()
            .filter(|(_, letter)| words.iter().any(|word| char::from(word.letter) == *letter))
            .map(|(axis, _)| axis)
            .collect();
        if named.is_empty() {
            self.at = [0.0; 3];
        } else {
            for axis in named {
                self.at[axis] = 0.0;
            }
        }
    }

    /// `G92`: where the named axes are, without moving them; bare, every axis
    /// and the extruder are at zero.
    fn declare(&mut self, words: &[Word]) {
        if words.is_empty() {
            self.at = [0.0; 3];
            self.e = 0.0;
            return;
        }
        for (axis, letter) in ['X', 'Y', 'Z'].into_iter().enumerate() {
            if let Some(value) = number(words, letter).filter(|value| value.abs() <= AXIS_LIMIT) {
                self.at[axis] = value;
            }
        }
        if let Some(value) = number(words, 'E') {
            self.e = value;
        }
    }

    /// `M73`: the normal mode's estimate of the minutes left, `P` and `R`, and
    /// the minutes to the next planned change, `C`.
    fn estimate(&mut self, words: &[Word]) {
        if let Some(minutes) = number(words, 'C').filter(|minutes| *minutes >= 0.0) {
            self.change_minutes.push(Mark {
                at: self.read,
                value: whole(minutes),
            });
        }
        if number(words, 'P').is_none() {
            return;
        }
        if let Some(minutes) = number(words, 'R').filter(|minutes| *minutes >= 0.0) {
            self.time_left.push(Mark {
                at: self.read,
                value: whole(minutes),
            });
        }
    }

    /// `M600` or `M601`: a stop the file plans, carrying the colour the line
    /// just before it named.
    fn planned(&mut self, kind: PlannedChangeKind) {
        let named = self.colour_comment.take();
        if self.changes.len() >= CHANGE_LIMIT {
            return;
        }
        let color = match kind {
            PlannedChangeKind::ColorChange => named
                .filter(|(line, _)| line + 1 == self.lines)
                .map(|(_, colour)| colour),
            PlannedChangeKind::Pause => None,
        };
        let layer = if self.laid_in_layers == self.layers.len() {
            self.layers.len()
        } else {
            self.layers.len() - 1
        };
        self.changes.push(ChangeDraft {
            kind,
            offset: self.line_began,
            at: self.read,
            layer,
            color,
            fed_before_mm: self.extruded_mm,
        });
    }

    /// `M221 S<percent>`: the flow factor.
    fn flow_factor(&mut self, words: &[Word]) {
        if let Some(percent) = number(words, 'S').filter(|percent| *percent >= 0.0) {
            mark_setting(&mut self.flow, self.read, percent / 100.0);
        }
    }

    /// `M104 S<c>`, or `M109 S<c>` or `R<c>`: tool 0's nozzle target, when the
    /// line names no other tool.
    fn nozzle_target(&mut self, code: u32, words: &[Word]) {
        if number(words, 'T').is_some_and(|tool| tool != 0.0) {
            return;
        }
        let target =
            number(words, 'S').or_else(|| (code == 109).then(|| number(words, 'R')).flatten());
        if let Some(target_c) = target.filter(|target| *target >= 0.0) {
            mark_setting(&mut self.nozzle, self.read, target_c);
        }
    }

    /// `M220 S<percent>`: a speed the file sets, kept up to
    /// [`CHAMBER_COMMAND_LIMIT`] of them.
    fn speed(&mut self, words: &[Word]) {
        if let Some(percent) = number(words, 'S')
            && self.speeds.len() < CHAMBER_COMMAND_LIMIT
        {
            self.speeds.push(percent);
        }
    }

    /// `M593`: input shaping, kept up to [`CHAMBER_COMMAND_LIMIT`] of them,
    /// when each value it gives is in its domain ([`InputShaping::in_domain`]).
    fn input_shaping(&mut self, words: &[Word]) {
        if self.shaping.len() >= CHAMBER_COMMAND_LIMIT {
            return;
        }
        let bare = |letter: u8| {
            words
                .iter()
                .any(|word| word.letter == letter && word.value.is_nan())
        };
        let axis = if bare(b'X') {
            Some(ShapedAxis::X)
        } else if bare(b'Y') {
            Some(ShapedAxis::Y)
        } else {
            None
        };
        let shaper = number(words, 'T')
            .filter(|value| (0.0..=f64::from(u8::MAX)).contains(value))
            .and_then(|value| format!("{:.0}", value.trunc()).parse::<u8>().ok());
        let shaping = InputShaping {
            axis,
            shaper,
            frequency_hz: number(words, 'F'),
            damping: number(words, 'D'),
        };
        // A frequency or damping no shaper can hold sets nothing to put back.
        if shaping.in_domain() {
            self.shaping.push(Mark {
                at: self.read,
                value: shaping,
            });
        }
    }

    /// `M141 S<c>`, or `M191 S<c>` or `R<c>`: the chamber's target.
    fn chamber_target(&mut self, code: u32, words: &[Word]) {
        let target =
            number(words, 'S').or_else(|| (code == 191).then(|| number(words, 'R')).flatten());
        if let Some(target_c) = target {
            self.keep_chamber(ChamberCommand::Target { target_c });
        }
    }

    /// Keep one chamber command, up to [`CHAMBER_COMMAND_LIMIT`] of them.
    fn keep_chamber(&mut self, command: ChamberCommand) {
        if self.chamber.len() < CHAMBER_COMMAND_LIMIT {
            self.chamber.push(command);
        }
    }

    /// `M106 S<speed>` or `M107`: the part-cooling fan, in percent; with
    /// `P3`, the chamber's fans, `R` handing them back to the firmware.
    fn fan_speed(&mut self, words: &[Word], command: Fan) {
        if number(words, 'P') == Some(CHAMBER_FAN) {
            let mode = match command {
                Fan::Off => ChamberFanMode::Percent { percent: 0.0 },
                Fan::Set if words.iter().any(|word| char::from(word.letter) == 'R') => {
                    ChamberFanMode::Automatic
                }
                Fan::Set => {
                    let speed = number(words, 'S').unwrap_or(FAN_FULL);
                    ChamberFanMode::Percent {
                        percent: (speed.clamp(0.0, FAN_FULL) / FAN_FULL * 100.0).round(),
                    }
                }
            };
            self.keep_chamber(ChamberCommand::Fans { mode });
            return;
        }
        if number(words, 'P').is_some_and(|fan| fan != 0.0) {
            return;
        }
        let speed = match command {
            Fan::Off => 0.0,
            Fan::Set => number(words, 'S').unwrap_or(FAN_FULL),
        };
        let percent = (speed.clamp(0.0, FAN_FULL) / FAN_FULL * 100.0).round();
        mark_setting(&mut self.fan, self.read, percent);
    }

    /// `M486`: an object starting, stopping, or being named.
    fn object(&mut self, raw: &[u8], words: &[Word]) {
        // A name labels the file's objects, though none is kept: an object is
        // its place on the bed.
        if raw
            .strip_prefix(b"M486")
            .is_some_and(|rest| rest.trim_ascii_start().starts_with(b"A"))
        {
            self.labelled_objects = true;
            return;
        }
        // An object is a whole number, and `-1` alone stops laying one down;
        // any other number names no object and changes nothing.
        let Some(number) = number(words, 'S')
            .filter(|number| (number - number.round()).abs() < f64::EPSILON && *number >= -1.0)
        else {
            return;
        };
        self.labelled_objects = true;
        if number < 0.0 {
            self.current_object = None;
            self.reached_last = None;
            return;
        }
        let id = whole(number);
        let place = if let Some(place) = self.object_numbers.get(&id) {
            *place
        } else if self.objects.len() >= OBJECT_LIMIT {
            self.current_object = None;
            self.reached_last = None;
            return;
        } else {
            self.objects.push(ObjectDraft::default());
            self.object_numbers.insert(id, self.objects.len() - 1);
            self.objects.len() - 1
        };
        self.current_object = Some(place);
        self.reached_last = None;
        self.blocks.push((self.read, place));
    }
}

/// A colour written `#RRGGBB`, upper-cased; nothing for anything else.
fn colour_of(text: &str) -> Option<String> {
    let text = text.trim();
    let hex = text.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| text.to_ascii_uppercase())
}

/// Record a value a file set, where it set it — every time, the same value
/// included, because a command repeating a value still puts it back over a
/// change made since.
fn mark_setting(marks: &mut Vec<Mark<f64>>, at: u64, value: f64) {
    marks.push(Mark { at, value });
}

/// The whole number nearest a value a file wrote, which every word is
/// bounded well inside [`i64`] by.
fn whole(value: f64) -> i64 {
    format!("{:.0}", value.round()).parse().unwrap_or_default()
}

/// A length rounded to a tenth of a millimetre before a bed area is widened
/// to whole millimetres, so that an arc's extreme computed a hair past a whole
/// number does not widen it by a millimetre more.
fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Grow a rectangle to reach a point.
fn grow(bounds: &mut Option<[f64; 4]>, x: f64, y: f64) {
    *bounds = Some(match *bounds {
        None => [x, y, x, y],
        Some([least_x, least_y, most_x, most_y]) => {
            [least_x.min(x), least_y.min(y), most_x.max(x), most_y.max(y)]
        }
    });
}

/// Which way an arc turns: `G2` clockwise, `G3` counter-clockwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// `G2`.
    Clockwise,
    /// `G3`.
    CounterClockwise,
}

/// What a part-cooling fan command does: `M106` sets a speed, `M107` turns
/// the fan off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fan {
    /// `M106`, at its `S` speed or full.
    Set,
    /// `M107`.
    Off,
}

/// The points of an arc's circle at which it reaches furthest along X or Y,
/// of the part of the circle the arc sweeps: what an arc lays beyond its two
/// ends.
///
/// The centre is the one `I` and `J` name, or for the `R` form the one on the
/// side of the chord the direction and the radius's sign choose. `G2` sweeps
/// clockwise and `G3` counter-clockwise; an arc ending where it began is the
/// whole circle.
fn arc_extremes(
    words: &Move,
    turn: Turn,
    start: [f64; 3],
    end: [f64; 3],
) -> impl Iterator<Item = [f64; 2]> {
    let reach = arc_of(words, turn, start, end).map(|arc| {
        let ArcGeometry {
            centre,
            radius,
            base,
            sweep,
            ..
        } = arc;
        let tau = core::f64::consts::TAU;
        (0..4).filter_map(move |quarter| {
            let angle = core::f64::consts::FRAC_PI_2 * f64::from(quarter);
            ((angle - base).rem_euclid(tau) <= sweep + 1e-9).then(|| {
                [
                    centre[0] + radius * angle.cos(),
                    centre[1] + radius * angle.sin(),
                ]
            })
        })
    });
    reach.into_iter().flatten()
}

/// One arc's circle and the part of it swept.
#[derive(Debug, Clone, Copy)]
struct ArcGeometry {
    /// The circle's centre in bed mm, from `I`/`J` or the `R` form.
    centre: [f64; 2],
    /// The distance from that centre to the move's start, in mm.
    radius: f64,
    /// The angle the sweep starts at, counter-clockwise: the arc's start for
    /// `G3`, its end for `G2`.
    base: f64,
    /// How far it turns, as a positive angle; a whole turn for an arc ending
    /// where it began.
    sweep: f64,
    /// The direction it is laid in.
    turn: Turn,
}

/// The circle an arc lies on and the part of it swept: the centre `I` and `J`
/// name, or for the `R` form the one [`centre_of_radius`] finds. Nothing for
/// an `R` arc with no circle.
fn arc_of(words: &Move, turn: Turn, start: [f64; 3], end: [f64; 3]) -> Option<ArcGeometry> {
    let centre = words.r.map_or_else(
        || {
            Some([
                start[0] + words.i.unwrap_or(0.0),
                start[1] + words.j.unwrap_or(0.0),
            ])
        },
        |radius| centre_of_radius(radius, turn, start, end),
    )?;
    let radius = (start[0] - centre[0]).hypot(start[1] - centre[1]);
    let from = (start[1] - centre[1]).atan2(start[0] - centre[0]);
    let to = (end[1] - centre[1]).atan2(end[0] - centre[0]);
    let tau = core::f64::consts::TAU;
    // How far the arc turns, counter-clockwise from `base`, as a positive
    // sweep: a clockwise arc is the same sweep taken from its end.
    let (base, sweep) = match turn {
        Turn::Clockwise => (to, (from - to).rem_euclid(tau)),
        Turn::CounterClockwise => (from, (to - from).rem_euclid(tau)),
    };
    let sweep = if sweep < 1e-9 { tau } else { sweep };
    Some(ArcGeometry {
        centre,
        radius,
        base,
        sweep,
        turn,
    })
}

/// What one move lays, which each of its segments carries.
#[derive(Debug, Clone, Copy)]
struct Laid {
    /// What it lays.
    kind: ExtrusionKind,
    /// At what width.
    width_mm: f32,
    /// The file offset just past its line.
    ends_at: u64,
}

/// A move's toolpath segments: the move itself, or an arc cut into chords
/// of at most [`CHORD_MM`] from its start to its end, in the direction laid.
fn collect_segments(
    collected: &mut Vec<ToolpathSegment>,
    laid: Laid,
    start: [f64; 3],
    end: [f64; 3],
    arc: Option<ArcGeometry>,
) {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "bed millimetres are far inside f32's range; a toolpath is drawn, not measured"
    )]
    let at = |x: f64, y: f64| [x as f32, y as f32];
    let Some(arc) = arc else {
        collected.push(ToolpathSegment {
            from_mm: at(start[0], start[1]),
            to_mm: at(end[0], end[1]),
            kind: laid.kind,
            width_mm: laid.width_mm,
            ends_at: laid.ends_at,
        });
        return;
    };
    let length = arc.sweep * arc.radius;
    let chords = (length / CHORD_MM).ceil().clamp(1.0, 4096.0);
    let (from, step) = match arc.turn {
        Turn::CounterClockwise => (arc.base, arc.sweep / chords),
        Turn::Clockwise => (arc.base + arc.sweep, -arc.sweep / chords),
    };
    let mut previous = at(start[0], start[1]);
    let mut k = 1.0;
    while k < chords {
        let angle = from + step * k;
        let next = at(
            arc.centre[0] + arc.radius * angle.cos(),
            arc.centre[1] + arc.radius * angle.sin(),
        );
        collected.push(ToolpathSegment {
            from_mm: previous,
            to_mm: next,
            kind: laid.kind,
            width_mm: laid.width_mm,
            ends_at: laid.ends_at,
        });
        previous = next;
        k += 1.0;
    }
    collected.push(ToolpathSegment {
        from_mm: previous,
        to_mm: at(end[0], end[1]),
        kind: laid.kind,
        width_mm: laid.width_mm,
        ends_at: laid.ends_at,
    });
}

/// The centre of an `R`-form arc: on the chord's perpendicular, on the side a
/// clockwise or counter-clockwise turn of a short arc puts it, and on the other
/// side for a negative radius, which asks for the long way round. Nothing when
/// the chord is longer than the circle allows, or the arc ends where it began.
fn centre_of_radius(radius: f64, turn: Turn, start: [f64; 3], end: [f64; 3]) -> Option<[f64; 2]> {
    let chord = [end[0] - start[0], end[1] - start[1]];
    let length = chord[0].hypot(chord[1]);
    if length <= TRAVEL_MM || length > 2.0 * radius.abs() {
        return None;
    }
    let rise = (radius * radius - length * length / 4.0).max(0.0).sqrt();
    let left = match turn {
        Turn::Clockwise => -1.0,
        Turn::CounterClockwise => 1.0,
    };
    let side = left * radius.signum() * rise / length;
    Some([
        start[0] + chord[0] / 2.0 - chord[1] * side,
        start[1] + chord[1] / 2.0 + chord[0] * side,
    ])
}

/// The words of a command, each a letter, the text after it and the number
/// that text is when it is one, up to [`WORD_COUNT`] of them: up to the `;`
/// a comment starts at or the `*` a checksum does.
///
/// Each number is read by [`number_at`].
fn words(command: &[u8]) -> Words {
    let mut found = Words {
        held: [Word {
            letter: 0,
            value: f64::NAN,
        }; WORD_COUNT],
        len: 0,
        first_code: None,
        second_code: None,
        numbered: false,
    };
    let length = command.len();
    let mut at = 0;
    while at < length {
        let letter = command[at];
        if letter == b';' || letter == b'*' {
            break;
        }
        at += 1;
        let upper = match letter {
            b'a'..=b'z' => letter - (b'a' - b'A'),
            b'A'..=b'Z' => letter,
            _ => continue,
        };
        let start = at;
        let (value, next) = number_at(command, at);
        at = next;
        let text = &command[start..at];
        // A command's code is the first word's, or the second's after a
        // line number, read as the whole number it is written as.
        if found.len == 0 {
            found.first_code = whole_number(text);
            found.numbered = upper == b'N';
        } else if found.len == 1 {
            found.second_code = whole_number(text);
        }
        if found.len < WORD_COUNT {
            found.held[found.len] = Word {
                letter: upper,
                value,
            };
            found.len += 1;
        }
    }
    found
}

/// The number a word carries, read from `at` to the next space, letter, `;`
/// or `*`, and the offset just past it; a word that is no number is not a
/// number.
///
/// The end is found with a plain loop rather than an iterator adaptor, and the
/// number is read by the standard library's own parse, which is compiled
/// optimised whatever this crate is built as: this runs for every number of
/// every move of a print.
fn number_at(line: &[u8], mut at: usize) -> (f64, usize) {
    let start = at;
    while at < line.len()
        && !matches!(line[at], b' ' | b'\t' | b';' | b'*' | b'A'..=b'Z' | b'a'..=b'z')
    {
        at += 1;
    }
    (decimal(&line[start..at]).unwrap_or(f64::NAN), at)
}

/// The words of a move this reader uses, each a number within reach when the
/// move carries it: where it goes, what it feeds, and an arc's centre or
/// radius.
#[derive(Debug, Clone, Copy, Default)]
struct Move {
    /// `X`.
    x: Option<f64>,
    /// `Y`.
    y: Option<f64>,
    /// `Z`.
    z: Option<f64>,
    /// `E`.
    e: Option<f64>,
    /// `I`.
    i: Option<f64>,
    /// `J`.
    j: Option<f64>,
    /// `R`.
    r: Option<f64>,
}

impl Move {
    /// A move's words, from a command read word by word.
    fn of(words: &[Word]) -> Self {
        Self {
            x: number(words, 'X'),
            y: number(words, 'Y'),
            z: number(words, 'Z'),
            e: number(words, 'E'),
            i: number(words, 'I'),
            j: number(words, 'J'),
            r: number(words, 'R'),
        }
    }
}

/// A move's words, read in one pass from what follows its `G0`–`G3`: the
/// first of each letter it uses, up to the `;` a comment starts at or the `*`
/// a checksum does. Every other word — the feedrate above all — is passed
/// over unread, which is what keeps this the cheap path through a print.
fn move_of(line: &[u8]) -> Move {
    let mut found = Move::default();
    let length = line.len();
    let mut at = 0;
    while at < length {
        let letter = line[at];
        at += 1;
        let slot = match letter {
            b';' | b'*' => break,
            b'X' | b'x' => &mut found.x,
            b'Y' | b'y' => &mut found.y,
            b'Z' | b'z' => &mut found.z,
            b'E' | b'e' => &mut found.e,
            b'I' | b'i' => &mut found.i,
            b'J' | b'j' => &mut found.j,
            b'R' | b'r' => &mut found.r,
            b'A'..=b'Z' | b'a'..=b'z' => {
                while at < length && !matches!(line[at], b' ' | b'\t' | b';' | b'*') {
                    at += 1;
                }
                continue;
            }
            _ => continue,
        };
        let (value, next) = number_at(line, at);
        at = next;
        if slot.is_none() {
            *slot = Some(value).filter(|value| value.is_finite() && value.abs() <= WORD_LIMIT);
        }
    }
    found
}

/// One word of a command: its letter, upper-cased, and the number it carries,
/// not a number when it carries none.
#[derive(Debug, Clone, Copy)]
struct Word {
    /// The letter.
    letter: u8,
    /// The number, `NaN` when the word's text is none.
    value: f64,
}

/// One command's words, held without allocating.
struct Words {
    /// The words, the first `len` of them read.
    held: [Word; WORD_COUNT],
    /// How many were read.
    len: usize,
    /// The first word's text, as a whole number when it is one.
    first_code: Option<u32>,
    /// The second word's text, as a whole number when it is one.
    second_code: Option<u32>,
    /// Whether the first word is a line number.
    numbered: bool,
}

impl Words {
    /// The words read.
    fn as_slice(&self) -> &[Word] {
        &self.held[..self.len]
    }
}

/// The whole number a command's code is, when it is digits alone.
fn whole_number(text: &[u8]) -> Option<u32> {
    let mut value: u32 = 0;
    let mut at = 0;
    while at < text.len() {
        let byte = text[at];
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
        at += 1;
    }
    (!text.is_empty()).then_some(value)
}

/// The number a word's text is, by the standard library's own parse.
fn decimal(text: &[u8]) -> Option<f64> {
    core::str::from_utf8(text).ok()?.parse::<f64>().ok()
}

/// The number one word carries, when the command has that word and it is a
/// number within reach.
fn number(words: &[Word], letter: char) -> Option<f64> {
    let mut at = 0;
    while at < words.len() {
        let Word {
            letter: word,
            value,
        } = words[at];
        if char::from(word) == letter {
            return Some(value).filter(|value| value.is_finite() && value.abs() <= WORD_LIMIT);
        }
        at += 1;
    }
    None
}

/// Build one file's index from its pieces, in order — what the whole-file
/// read does with the pieces it is handed.
#[must_use]
pub fn index_of(pieces: &[&[u8]]) -> GcodeIndex {
    let mut builder = IndexBuilder::new();
    for piece in pieces {
        let _ = builder.take(piece);
    }
    builder.finish()
}

/// One print's index, as the cache holds it.
#[derive(Debug, Default)]
enum Slot {
    /// Nothing is built and nothing is building.
    #[default]
    Empty,
    /// A build is under way, and these are waiting for it.
    Building(Vec<Waker>),
    /// Built.
    Ready(Arc<GcodeIndex>),
}

/// Every print's index, held for as long as this process runs.
#[derive(Debug, Default)]
pub struct GcodeIndexes {
    /// One slot per print that has been asked for.
    slots: Mutex<BTreeMap<PrintId, Slot>>,
    /// The frames each print's looks were given, by their capture time, with
    /// the file position the job had reached as each was taken: a look's
    /// record keeps no job, so a rise since one is measured from this. It is
    /// this process's alone, as the indexes are: a restarted one measures
    /// from periodic observations until its own looks are old enough.
    looked: Mutex<BTreeMap<PrintId, Vec<(Timestamp, i64)>>>,
}

/// What asking for one print's index answered.
#[derive(Debug)]
pub enum Claimed<'a> {
    /// It is built.
    Ready(Arc<GcodeIndex>),
    /// Nothing is building it, and this caller is to: it holds the claim.
    Build(BuildClaim<'a>),
}

/// The one caller building a print's index. Dropping it unfinished hands the
/// build to whoever asks next, and wakes everyone waiting.
#[derive(Debug)]
pub struct BuildClaim<'a> {
    /// The cache it was claimed from.
    indexes: &'a GcodeIndexes,
    /// The print it is building for.
    print_id: PrintId,
    /// Whether it has finished.
    done: bool,
}

impl BuildClaim<'_> {
    /// Hand the built index over, waking every caller waiting for it.
    #[must_use]
    pub fn finish(mut self, index: GcodeIndex) -> Arc<GcodeIndex> {
        let index = Arc::new(index);
        self.settle(Slot::Ready(Arc::clone(&index)));
        self.done = true;
        index
    }

    /// Put the slot into its next state and wake whoever waited.
    fn settle(&self, next: Slot) {
        let waiting = {
            let mut slots = self.indexes.held();
            let slot = slots.entry(self.print_id).or_default();
            match core::mem::replace(slot, next) {
                Slot::Building(waiting) => waiting,
                Slot::Empty | Slot::Ready(_) => Vec::new(),
            }
        };
        for waker in waiting {
            waker.wake();
        }
    }
}

impl Drop for BuildClaim<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.settle(Slot::Empty);
        }
    }
}

impl GcodeIndexes {
    /// The slots, held for one read or write.
    fn held(&self) -> std::sync::MutexGuard<'_, BTreeMap<PrintId, Slot>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One print's index when it is built, or the claim to build it, waiting
    /// while another caller is building it.
    pub const fn claim(&self, print_id: PrintId) -> Claim<'_> {
        Claim {
            indexes: self,
            print_id,
        }
    }

    /// One print's index, when it is built.
    #[must_use]
    pub fn built(&self, print_id: PrintId) -> Option<Arc<GcodeIndex>> {
        match self.held().get(&print_id) {
            Some(Slot::Ready(index)) => Some(Arc::clone(index)),
            _ => None,
        }
    }
}

/// The future [`GcodeIndexes::claim`] answers.
#[derive(Debug)]
pub struct Claim<'a> {
    /// The cache.
    indexes: &'a GcodeIndexes,
    /// The print.
    print_id: PrintId,
}

impl<'a> Future for Claim<'a> {
    type Output = Claimed<'a>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let mut slots = self.indexes.held();
        let slot = slots.entry(self.print_id).or_default();
        match slot {
            Slot::Ready(index) => Poll::Ready(Claimed::Ready(Arc::clone(index))),
            Slot::Building(waiting) => {
                if !waiting.iter().any(|held| held.will_wake(context.waker())) {
                    waiting.push(context.waker().clone());
                }
                Poll::Pending
            }
            Slot::Empty => {
                *slot = Slot::Building(Vec::new());
                Poll::Ready(Claimed::Build(BuildClaim {
                    indexes: self.indexes,
                    print_id: self.print_id,
                    done: false,
                }))
            }
        }
    }
}

/// The most indexes held at once. A print's index is a few tens of kilobytes,
/// and a supervisor watches one print at a time; this bounds what a server
/// running for months holds of prints long finished.
const HELD_INDEXES: usize = 16;

impl GcodeIndexes {
    /// Remember that a look or a check of one print was given a frame captured
    /// at `captured`, with the job at `position`, and forget what no rise can be
    /// measured from any more: every look older than the newest one already
    /// half an hour old before `now`, and the looks of prints beyond
    /// [`HELD_INDEXES`], oldest print first.
    pub(crate) fn note_look(
        &self,
        print_id: PrintId,
        captured: Timestamp,
        position: i64,
        now: Timestamp,
    ) {
        let mut looked = self.looked.lock().unwrap_or_else(PoisonError::into_inner);
        let frames = looked.entry(print_id).or_default();
        frames.push((captured, position));
        frames.sort_by_key(|(captured, _)| *captured);
        if let Ok(until) = now.plus_seconds(-RISE_WINDOW_S) {
            let aged = frames.partition_point(|(captured, _)| *captured <= until);
            frames.drain(..aged.saturating_sub(1));
        }
        while looked.len() > HELD_INDEXES {
            let Some(oldest) = looked.keys().next().copied() else {
                break;
            };
            let _ = looked.remove(&oldest);
        }
    }

    /// The newest look at one print whose frame was captured no later than
    /// `until`: its capture time and the job's position then.
    fn newest_look_until(&self, print_id: PrintId, until: Timestamp) -> Option<(Timestamp, i64)> {
        let looked = self.looked.lock().unwrap_or_else(PoisonError::into_inner);
        looked
            .get(&print_id)?
            .iter()
            .rev()
            .find(|(captured, _)| *captured <= until)
            .copied()
    }

    /// Let go of finished indexes beyond [`HELD_INDEXES`], keeping `keep`.
    fn trim(&self, keep: PrintId) {
        let mut slots = self.held();
        let ready: Vec<PrintId> = slots
            .iter()
            .filter(|(print_id, slot)| **print_id != keep && matches!(slot, Slot::Ready(_)))
            .map(|(print_id, _)| *print_id)
            .collect();
        let over = slots.len().saturating_sub(HELD_INDEXES);
        for print_id in ready.into_iter().take(over) {
            slots.remove(&print_id);
        }
    }
}

impl crate::supervisor::Supervisor {
    /// What the slicer planned at the job's current file position, building
    /// the print's index first when this supervisor has none for it.
    ///
    /// Nothing when the print is over, the job is not this print's file, the
    /// job reports no position, or the file could not be read — a read that
    /// failed builds nothing, so the next one tries again.
    ///
    /// # Errors
    ///
    /// The store's own error when the print's actions could not be read, as
    /// every other store read of the context answers it.
    pub(crate) async fn slicer_plan(
        &self,
        print: &crate::records::PrintRecord,
        job: Option<&printobserver_printer_api::JobSnapshot>,
        interventions: &[crate::records::Intervention],
    ) -> Result<Option<SlicerPlan>, crate::error::CoreError> {
        let Some((position, file)) = job
            .and_then(|job| job.file_position_bytes.zip(job.file_name.as_deref()))
            .filter(|(_, file)| {
                print.ended_at.is_none() && print.file_name.as_deref() == Some(*file)
            })
        else {
            return Ok(None);
        };
        let Some(index) = self.index_of(print.id, file).await else {
            return Ok(None);
        };
        let (flow, fan) = self
            .changes_since(print.id, &index, position, interventions)
            .await?;
        let mut plan = index.plan_with(position, flow, fan);
        plan.change_waiting = self
            .planned_change_waiting(print.id)
            .await?
            .map(|waiting| waiting.reached.change);
        plan.rise = self.rise_of(print.id, &index, position).await?;
        if plan.rise.is_none() {
            plan.unknown.push(PlanFact::Rise);
            plan.unknown.sort_unstable();
        }
        Ok(Some(plan))
    }

    /// How far the plan has risen since the newest frame at least
    /// [`RISE_WINDOW_S`] old that was seen — a periodic observation's, when it
    /// carries a position, or one a check or a look noted — and where the plan
    /// had the top then.
    async fn rise_of(
        &self,
        print_id: PrintId,
        index: &GcodeIndex,
        position: i64,
    ) -> Result<Option<Rise>, crate::error::CoreError> {
        use printobserver_types::EventPayload as _;

        use crate::kinds::PeriodicObservationPayload;

        let now = self.clock().now();
        let Ok(until) = now.plus_seconds(-RISE_WINDOW_S) else {
            return Ok(None);
        };
        let events = self
            .stores()
            .events
            .history(crate::store::HistoryQuery {
                print_id,
                kinds: printobserver_types::EventKind::new(PeriodicObservationPayload::KIND)
                    .into_iter()
                    .collect(),
                since: None,
                until: Some(until),
                limit: Some(1),
            })
            .await?;
        let observed = events.first().and_then(|event| {
            let observed = event.payload_as::<PeriodicObservationPayload>()?.ok()?;
            let earlier = observed.job?.file_position_bytes?;
            Some((
                observed.frame_captured_at.unwrap_or(event.received_at),
                earlier,
            ))
        });
        let looked = self.gcode_indexes().newest_look_until(print_id, until);
        let newest = match (observed, looked) {
            (Some(observed), Some(looked)) => Some(if looked.0 > observed.0 {
                looked
            } else {
                observed
            }),
            (observed, looked) => observed.or(looked),
        };
        Ok(newest.and_then(|(since, earlier)| {
            Some(Rise {
                since,
                mm: index.height_and_rise_since(earlier, position)?,
            })
        }))
    }

    /// One open print's G-code index, built from its file — and spooled —
    /// when this supervisor has none for it yet; nothing for a print the
    /// store does not hold or could not read, that has ended, names no file,
    /// or whose file could not be read.
    pub async fn print_gcode_index(&self, print_id: PrintId) -> Option<Arc<GcodeIndex>> {
        // A store that cannot be read answers nothing, as a print it does not
        // hold does, and its caller asks again at the next read. No test makes
        // the store fail here, since every store fake failure lands on the read
        // before this one; the same `None` for a print the store does not
        // hold is proved by `the_spool_goes_when_the_print_closes_and_strays_are_swept`,
        // and the alignment check's asking again by its retried-fetch journey.
        let print = self.stores().prints.print(print_id).await.ok()??;
        if print.ended_at.is_some() {
            return None;
        }
        self.index_of(print.id, print.file_name.as_deref()?).await
    }

    /// Delete one print's G-code spool, when there is one.
    pub(crate) fn drop_gcode_spool(&self, print_id: PrintId) {
        if let Some(directory) = self.config().gcode_spool_dir.as_deref() {
            let _ = std::fs::remove_file(crate::toolpath::spool_path(directory, print_id));
        }
    }

    /// Delete every G-code spool of a print that is not open: what a print
    /// closed while no supervisor was running left behind.
    ///
    /// # Errors
    ///
    /// The store's own error when the open prints could not be read.
    pub async fn sweep_gcode_spools(&self) -> Result<(), crate::error::CoreError> {
        let Some(directory) = self.config().gcode_spool_dir.clone() else {
            return Ok(());
        };
        let open: Vec<String> = self
            .stores()
            .prints
            .open_prints()
            .await?
            .iter()
            .map(|print| print.id.to_string())
            .collect();
        // A directory that cannot be listed, an entry that cannot be read and
        // a spool that cannot be removed each leave a file behind, which the
        // next start's sweep tries again. No test makes the filesystem refuse
        // them, since that needs one made to fail beneath a running server;
        // what proves the sweep is that it removes exactly the spools of
        // closed prints and nothing else, at start and on a close
        // (`the_spool_goes_when_the_print_closes_and_strays_are_swept`).
        let Ok(entries) = std::fs::read_dir(&directory) else {
            return Ok(());
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            // Only a file named for a print is a spool; anything else is left.
            let Some(print) = name
                .to_str()
                .and_then(|name| name.strip_suffix(crate::toolpath::SPOOL_SUFFIX))
                .filter(|print| print.parse::<PrintId>().is_ok())
            else {
                continue;
            };
            if !open.iter().any(|id| id == print) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    /// One print's index, built from its file when there is none yet.
    async fn index_of(&self, print_id: PrintId, file: &str) -> Option<Arc<GcodeIndex>> {
        // A name no file could carry is no file to read.
        let file_name = printobserver_types::FileName::new(file).ok()?;
        let claim = match self.gcode_indexes().claim(print_id).await {
            Claimed::Ready(index) => return Some(index),
            Claimed::Build(claim) => claim,
        };
        // A spool that cannot be created leaves an index with no toolpaths,
        // which is no reason to go without the plan.
        let mut builder = self
            .config()
            .gcode_spool_dir
            .as_deref()
            .and_then(|directory| {
                IndexBuilder::spooling(crate::toolpath::spool_path(directory, print_id)).ok()
            })
            .unwrap_or_default();
        self.read_gcode(file_name.clone(), &mut builder)
            .await
            .ok()?;
        let index = claim.finish(builder.finish());
        self.gcode_indexes().trim(print_id);
        if let Ok(body) = printobserver_types::EventBody::of(&crate::kinds::GcodeIndexedPayload {
            file_name,
            bytes: index.bytes(),
            layers: u64::try_from(index.layer_count()).unwrap_or(u64::MAX),
        }) {
            // The index is built whether or not the store takes the record of
            // it, and a check goes on without it.
            let _ = self.append_system_event(print_id, body).await;
        }
        Some(index)
    }

    /// The flow factor and the fan speed the latest change made through this
    /// program set, each when it was made after the file last set the same
    /// thing and still stands.
    ///
    /// A change is placed against the file by the position the print had last
    /// been read to have reached when it was made, at the file's start when no
    /// position had been read yet; a change whose bounded intervention has
    /// since expired stands no more, and one that stopped being timed because
    /// the operator keeps its setting stands on.
    async fn changes_since(
        &self,
        print_id: PrintId,
        index: &GcodeIndex,
        position: i64,
        interventions: &[crate::records::Intervention],
    ) -> Result<(Option<f64>, Option<f64>), crate::error::CoreError> {
        use printobserver_types::EventPayload as _;

        use crate::kinds::{
            ActionExecutedPayload, ActionRequestedPayload, InterventionExpiredPayload,
        };
        use crate::records::{InterventionOutcome, PrintAction};

        let kinds = [
            ActionRequestedPayload::KIND,
            ActionExecutedPayload::KIND,
            InterventionExpiredPayload::KIND,
        ]
        .iter()
        .filter_map(|kind| printobserver_types::EventKind::new(*kind).ok())
        .collect();
        let events = self
            .stores()
            .events
            .history(crate::store::HistoryQuery {
                print_id,
                kinds,
                since: None,
                until: None,
                limit: Some(crate::store::MAX_HISTORY_LIMIT),
            })
            .await?;
        let requested: BTreeMap<crate::records::ActionId, PrintAction> = events
            .iter()
            .filter_map(printobserver_types::EventRecord::payload_as::<ActionRequestedPayload>)
            .filter_map(Result::ok)
            .map(|payload| (payload.action_id, payload.action))
            .collect();
        let standing_on: Vec<crate::records::InterventionId> = events
            .iter()
            .filter_map(printobserver_types::EventRecord::payload_as::<InterventionExpiredPayload>)
            .filter_map(Result::ok)
            .filter(|settled| settled.outcome == InterventionOutcome::HeldByOperator)
            .map(|settled| settled.intervention_id)
            .chain(interventions.iter().map(|active| active.id))
            .collect();
        let mut flow = None;
        let mut fan = None;
        // Newest first, so the first change of each kind is the latest.
        for executed in events
            .iter()
            .filter_map(printobserver_types::EventRecord::payload_as::<ActionExecutedPayload>)
            .filter_map(Result::ok)
        {
            let standing = executed
                .intervention_id
                .is_none_or(|opened| standing_on.contains(&opened));
            // Where in the file the change was made; one made before any
            // position was known is placed at the file's start.
            let made = executed
                .file_position_bytes
                .and_then(|made| u64::try_from(made).ok())
                .unwrap_or(0);
            let after = |set: Option<SetInFile>| set.is_none_or(|set| made >= set.at);
            match requested.get(&executed.action_id) {
                Some(PrintAction::SetFlowrateFactor { factor, .. }) if flow.is_none() => {
                    flow = Some((standing && after(index.flow_at(position))).then_some(*factor));
                }
                Some(PrintAction::SetFanPercent { percent, .. }) if fan.is_none() => {
                    fan = Some((standing && after(index.fan_at(position))).then_some(*percent));
                }
                _ => {}
            }
        }
        Ok((flow.flatten(), fan.flatten()))
    }
}

#[cfg(test)]
mod tests {
    use super::{GcodeIndexes, HELD_INDEXES, OVER_AIR, RISE_WINDOW_S, SUPPORTS, WALLS};
    use crate::toolpath::ExtrusionKind;

    /// The type names the plan's facts single out are the ones the toolpath
    /// draws in the same kinds: a wall is drawn as a wall, a support as a
    /// support, and what is laid over air as a bridge or an overhang.
    #[test]
    fn the_plans_type_names_map_to_the_kinds_the_toolpath_draws() {
        for name in WALLS {
            assert_eq!(ExtrusionKind::of_type(name), ExtrusionKind::Wall, "{name}");
        }
        for name in SUPPORTS {
            assert_eq!(
                ExtrusionKind::of_type(name),
                ExtrusionKind::Support,
                "{name}"
            );
        }
        for name in OVER_AIR {
            assert!(
                matches!(
                    ExtrusionKind::of_type(name),
                    ExtrusionKind::Bridge | ExtrusionKind::Overhang
                ),
                "{name}"
            );
        }
    }
    use printobserver_types::{PrintId, Timestamp};

    /// An instant some seconds after another.
    fn after(start: Timestamp, seconds: i64) -> Timestamp {
        start.plus_seconds(seconds).expect("an instant")
    }

    /// What is remembered of one print's looks, oldest first.
    fn held(indexes: &GcodeIndexes, print_id: PrintId) -> Vec<(Timestamp, i64)> {
        indexes
            .looked
            .lock()
            .expect("the looks are held")
            .get(&print_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Of the looks already half an hour old, only the newest is kept: it is
    /// the one a rise is measured from until a newer look ages.
    #[test]
    fn the_newest_aged_look_is_kept_and_every_older_one_let_go() {
        let indexes = GcodeIndexes::default();
        let print = PrintId::new();
        let start = Timestamp::now();
        indexes.note_look(print, start, 10, start);
        indexes.note_look(print, after(start, 60), 20, after(start, 60));
        let now = after(start, 60 + RISE_WINDOW_S + 30);
        indexes.note_look(print, now, 30, now);

        assert_eq!(
            held(&indexes, print),
            vec![(after(start, 60), 20), (now, 30)]
        );
        assert_eq!(
            indexes.newest_look_until(print, after(now, -RISE_WINDOW_S)),
            Some((after(start, 60), 20))
        );
        assert_eq!(indexes.newest_look_until(print, after(start, 30)), None);
    }

    /// Past as many prints as indexes are held, the looks of the oldest print
    /// are let go first.
    #[test]
    fn the_looks_of_prints_beyond_the_held_count_are_let_go_oldest_first() {
        let indexes = GcodeIndexes::default();
        let now = Timestamp::now();
        let mut prints: Vec<PrintId> = (0..=HELD_INDEXES).map(|_| PrintId::new()).collect();
        prints.sort_unstable();
        for print in &prints {
            indexes.note_look(*print, now, 1, now);
        }

        assert!(held(&indexes, prints[0]).is_empty());
        for print in &prints[1..] {
            assert_eq!(held(&indexes, *print), vec![(now, 1)]);
        }
    }
}
