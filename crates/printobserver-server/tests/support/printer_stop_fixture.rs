//! What the printer says and prints in the printer-stop, resume and chamber
//! journeys.
//!
//! **Every value here is synthetic but the recorded excerpts** —
//! [`RECORDED_STALL`], [`RECORDED_CONTINUE`] and [`RECORDED_TEMPERATURES`] —
//! which were recorded from a real print, a Prusa CORE One printing PETG, as
//! `OctoPrint` showed them, and say so where they are declared. Each synthetic
//! terminal line is written by hand in the format Prusa's firmware 6.8.1
//! prints it, shown the way `OctoPrint` 1.11.8's terminal shows a line it
//! received (`Recv: ` before it). The G-code is generated in `PrusaSlicer`'s
//! syntax, not sliced.

use core::fmt::Write as _;

/// The file every journey prints.
pub const FILE: &str = "benchy.gcode";

/// What the file's analysis says tool 0 feeds over the whole of it, in
/// millimetres.
pub const ANALYSED_MM: f64 = 8_000.0;

/// The nozzle temperature the print runs at, in degrees Celsius.
pub const NOZZLE_C: f64 = 215.0;

/// The bed temperature the print runs at, in degrees Celsius.
pub const BED_C: f64 = 60.0;

/// Synthetic: the firmware's line for an extruder stall, which it prints as it
/// parks the head and waits at its own screen.
pub const STALL: &str = "Recv: E-motor stall detected";

/// Synthetic: the firmware saying it is still inside a command.
pub const BUSY_PROCESSING: &str = "Recv: echo:busy: processing";

/// Synthetic: the firmware saying it waits for a person.
pub const BUSY_PAUSED_FOR_USER: &str = "Recv: echo:busy: paused for user";

/// Synthetic: a position report for the head parked at the stall.
pub const PARKED: &str = "Recv: X:242.00 Y:-9.00 Z:29.00 E:0.00 Count A:0 B:0 Z:0";

/// Recorded from a real PETG print on a Prusa CORE One, as `OctoPrint`
/// showed the lines the printer sent, in the order they arrived: its
/// extruder motor stalls, it lowers the bed 50 mm and parks the head, the job
/// reading `Printing` throughout.
pub const RECORDED_STALL: [&str; 4] = [
    "Recv: E-motor stall detected",
    "Recv: X:94.83 Y:74.69 Z:69.00 E:91.75 Count A:17222 B:2046 Z:27824",
    "Recv: X:202.00 Y:-13.00 Z:69.00 E:91.75 Count A:19200 B:21841 Z:27636",
    "Recv: X:202.00 Y:-13.00 Z:69.00 E:91.75 Count A:19200 B:21841 Z:27636",
];

/// Recorded from the same print, following [`RECORDED_STALL`]: a person
/// clears the filament and presses Continue at the printer's screen, and the
/// head returns to the part at layer height 19.
pub const RECORDED_CONTINUE: [&str; 3] = [
    "Recv: X:202.00 Y:-13.00 Z:69.00 E:41.75 Count A:19200 B:21841 Z:27636",
    "Recv: X:94.83 Y:74.69 Z:69.00 E:89.75 Count A:17222 B:2046 Z:27824",
    "Recv: X:92.15 Y:77.17 Z:19.00 E:99.94 Count A:17201 B:1523 Z:7827",
];

/// Synthetic: the firmware asking its host to pause.
pub const HOST_PAUSE: &str = "Recv: // action:pause";

/// Synthetic: the firmware telling its host it has paused.
pub const HOST_PAUSED: &str = "Recv: // action:paused";

/// Synthetic: the firmware telling its host it is printing again, which it says
/// once it has heated back up and moved back over the print, whoever resumed
/// it.
pub const HOST_RESUME: &str = "Recv: // action:resume";

/// Synthetic: `OctoPrint` sending the firmware's own pause.
pub const SENT_OWN_PAUSE: &str = "Send: N12401 M601*92";

/// Synthetic: `OctoPrint` sending the firmware's own resume, which the firmware
/// acknowledges at once and answers with [`HOST_RESUME`] only once it is
/// printing again.
pub const SENT_OWN_RESUME: &str = "Send: N12438 M602*90";

/// Synthetic: the one line of the file `OctoPrint` sends straight after the
/// resume, before the firmware takes nothing more for as long as it heats up.
pub const FIRST_FILE_LINE: &str = "M204 P3000";

/// Recorded from a real print: three of the temperature reports a Prusa
/// CORE One printing PETG sent, as `OctoPrint` showed them, each with what it
/// says of the chamber and the heatbreak — the chamber's temperature (`C@:`),
/// and the heatbreak's temperature and target (`X:`).
pub const RECORDED_TEMPERATURES: [(&str, f64, f64, f64); 3] = [
    (
        "Recv:  T:251.02/250.00 B:84.95/85.00 X:50.45/36.00 A:52.71/0.00 @:137 B@:73 C@:41.61 \
         HBR@:255",
        41.61,
        50.45,
        36.0,
    ),
    (
        "Recv:  T:250.85/250.00 B:84.91/85.00 X:50.19/36.00 A:52.69/0.00 @:138 B@:75 C@:41.50 \
         HBR@:255",
        41.5,
        50.19,
        36.0,
    ),
    (
        "Recv:  T:248.41/250.00 B:85.39/85.00 X:48.15/36.00 A:53.13/0.00 @:96 B@:66 C@:40.41 \
         HBR@:255",
        40.41,
        48.15,
        36.0,
    ),
];

/// The heatbreak's target in every synthetic temperature report, in degrees
/// Celsius: what the firmware reports it as.
pub const HEATBREAK_TARGET_C: f64 = 36.0;

/// Synthetic: a temperature report naming the chamber at `chamber_c` and the
/// heatbreak at `heatbreak_c`, in the firmware's own format.
#[must_use]
pub fn temperatures(chamber_c: f64, heatbreak_c: f64) -> String {
    format!(
        "Recv:  T:{NOZZLE_C:.2}/{NOZZLE_C:.2} B:{BED_C:.2}/{BED_C:.2} \
         X:{heatbreak_c:.2}/{HEATBREAK_TARGET_C:.2} A:40.00/0.00 @:90 B@:40 C@:{chamber_c:.2} \
         HBR@:255"
    )
}

/// Synthetic: a temperature report naming neither the chamber nor the
/// heatbreak, as a printer with neither sends one.
pub const NO_CHAMBER_TEMPERATURES: &str =
    "Recv:  T:215.00/215.00 B:60.00/60.00 A:40.00/0.00 @:90 B@:40";

/// The chamber target the chamber journeys' file sets, as the file writes it.
pub const FILE_CHAMBER_TARGET: &str = "M141 S35";

/// That target, in degrees Celsius.
pub const FILE_CHAMBER_TARGET_C: f64 = 35.0;

/// How many layers the generated file has.
pub const LAYERS: u32 = 150;

/// The layer the extruder stalls on.
pub const STALL_LAYER: u32 = 138;

/// The layer the file plans a colour change before.
pub const PLANNED_CHANGE_LAYER: u32 = 40;

/// A layer the file plans nothing on, for an unplanned filament change.
pub const UNPLANNED_LAYER: u32 = 100;

/// One layer's height in millimetres: layer 138 is at 19.00 mm, and each
/// neighbour is at a different height.
#[must_use]
pub fn z_of(layer: u32) -> f64 {
    (19.0 * f64::from(layer) / f64::from(STALL_LAYER) * 100.0).round() / 100.0
}

/// The generated file, with where its layers and its planned change begin.
pub struct Gcode {
    /// The file's text.
    pub text: String,
    /// The offset of each layer's `;LAYER_CHANGE` line, layer 1 first.
    layer_at: Vec<i64>,
    /// The offset of the planned change's `M600` line.
    pub change_at: i64,
}

impl Gcode {
    /// The file's size in bytes.
    #[must_use]
    pub fn size(&self) -> i64 {
        i64::try_from(self.text.len()).expect("a small file")
    }

    /// An offset `into` bytes past the start of one layer, inside that layer.
    ///
    /// # Panics
    ///
    /// Panics when the offset is not inside the layer.
    #[must_use]
    pub fn in_layer(&self, layer: u32, into: i64) -> i64 {
        let index = usize::try_from(layer - 1).expect("a small layer");
        let at = self.layer_at[index] + into;
        assert!(
            self.layer_at.get(index + 1).is_none_or(|next| at < *next),
            "{into} bytes into layer {layer} is past it"
        );
        at
    }
}

/// Synthetic: a print of a hollow 20 mm square in `PrusaSlicer` 2.9.6's G-code
/// syntax, [`LAYERS`] layers high, with one planned colour change before layer
/// [`PLANNED_CHANGE_LAYER`].
#[must_use]
pub fn gcode() -> Gcode {
    gcode_with("")
}

/// Synthetic: [`gcode`] setting the chamber's target with
/// [`FILE_CHAMBER_TARGET`] as it starts, as a slice for an enclosed printer
/// does.
#[must_use]
pub fn chamber_gcode() -> Gcode {
    gcode_with(&format!("{FILE_CHAMBER_TARGET}\n"))
}

/// The generated file, its start carrying `start` after the bed's target.
fn gcode_with(start: &str) -> Gcode {
    let mut text = String::from(
        "; Synthetic: generated by a test in PrusaSlicer 2.9.6's G-code syntax, not sliced \
         by it.\n\
         ; generated by PrusaSlicer 2.9.6+linux-x64-GTK3 on 2026-12-01 at 09:00:00 UTC\n\n\
         M107\n;TYPE:Custom\nM83 ; use relative distances for extrusion\nG90\nG28\n\
         M104 S215\nM140 S60\n",
    );
    text.push_str(start);
    text.push_str("G1 Z0.2 F720\n");
    let mut layer_at = Vec::new();
    let mut change_at = 0;
    for layer in 1..=LAYERS {
        layer_at.push(i64::try_from(text.len()).expect("a small file"));
        let z = z_of(layer);
        let _ = write!(
            text,
            ";LAYER_CHANGE\n;Z:{z:.2}\n;HEIGHT:0.14\n;BEFORE_LAYER_CHANGE\nG92 E0.0\n;{z:.2}\n\n\
             G1 Z{z:.2} F720\n;AFTER_LAYER_CHANGE\n;{z:.2}\n"
        );
        if layer == PLANNED_CHANGE_LAYER {
            text.push_str(";COLOR_CHANGE,T0,#FF0000\n");
            change_at = i64::try_from(text.len()).expect("a small file");
            text.push_str("M600\nG1 E0.3 F1500 ; prime after color change\n");
        }
        text.push_str("G1 X100 Y100 F12000\n;TYPE:External perimeter\n;WIDTH:0.45\n");
        for pass in 0..10 {
            let inset = f64::from(pass) * 0.4;
            let (low, high) = (100.0 + inset, 120.0 - inset);
            let _ = write!(
                text,
                "G1 X{high:.3} Y{low:.3} E.65\nG1 X{high:.3} Y{high:.3} E.65\n\
                 G1 X{low:.3} Y{high:.3} E.65\nG1 X{low:.3} Y{low:.3} E.65\n"
            );
        }
    }
    text.push_str(
        ";TYPE:Custom\nG1 E-2 F2100 ; retract\nG1 Z30 F720\nM107\nM84 ; disable motors\n\n\
         ; prusaslicer_config = begin\n; filament_colour = #ffffff;#ff0000\n\
         ; filament_type = PLA\n; prusaslicer_config = end\n",
    );
    Gcode {
        text,
        layer_at,
        change_at,
    }
}
