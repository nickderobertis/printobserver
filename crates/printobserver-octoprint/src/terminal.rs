//! The one place a terminal line becomes a fact.
//!
//! `OctoPrint` shows every line its printer sends it on the push socket's
//! terminal, prefixed `Recv: `, and every line it sends prefixed `Send: `.
//! What a line *means* is the firmware's wording, and this module is the only
//! place in the workspace that knows it: everything above the printer port
//! reads a [`TerminalFact`] and never a line.
//!
//! Each kind of line is one [`LineKind`] in [`LINE_KINDS`], tried in order, so
//! a reader needing another kind of line adds one entry there and touches
//! nothing else. A line no entry reads — a sent command, an `ok`, a
//! temperature report, or a line of a kind not yet read at all — is no fact,
//! and is never an error: the firmware's own chatter is not this program's to
//! refuse.
//!
//! The wording read here is Prusa's firmware 6.8.1 as its public source prints
//! it, and `OctoPrint` 1.11.8's terminal as its public source shows it:
//!
//! * an extruder stall prints `E-motor stall detected`, and the firmware then
//!   parks the head and waits at its own screen;
//! * a pause or a resume the firmware asks of its host is the host action
//!   command `// action:pause` or `// action:resume`, and the notices it sends
//!   once it has done one of them itself, `// action:paused` and
//!   `// action:resumed`, are read as the same request;
//! * a firmware still inside a command it has not finished says
//!   `echo:busy: processing`, or `echo:busy: paused for user` while it waits
//!   for a person;
//! * the reply to `M114` states each axis, `X:202.00 Y:-13.00 Z:69.20 E:0.00`.

use printobserver_printer_api::{AxisPosition, TerminalFact};

/// The prefix `OctoPrint` shows a line the printer sent with.
const RECEIVED: &str = "Recv:";

/// The prefix Marlin-derived firmware puts before an informational line.
const ECHO: &str = "echo:";

/// One kind of line the reader knows, and how it reads one.
pub struct LineKind {
    /// What the kind is, for a reader of this table.
    pub name: &'static str,
    /// The fact a received line's text — `Recv: ` and any `echo:` taken off,
    /// and trimmed — states, when it is one of this kind.
    pub read: fn(&str) -> Option<TerminalFact>,
}

/// Every kind of line read, in the order each is tried.
pub const LINE_KINDS: [LineKind; 4] = [
    LineKind {
        name: "extruder stall",
        read: extruder_stall,
    },
    LineKind {
        name: "host action",
        read: host_action,
    },
    LineKind {
        name: "busy",
        read: busy,
    },
    LineKind {
        name: "position report",
        read: position_report,
    },
];

/// What one terminal line, as `OctoPrint` shows it, says the printer did;
/// nothing for a line it says nothing about.
#[must_use]
pub fn fact_of(line: &str) -> Option<TerminalFact> {
    let received = line.strip_prefix(RECEIVED)?.trim();
    let text = received.strip_prefix(ECHO).map_or(received, str::trim);
    LINE_KINDS.iter().find_map(|kind| (kind.read)(text))
}

/// `E-motor stall detected`.
fn extruder_stall(text: &str) -> Option<TerminalFact> {
    text.starts_with("E-motor stall detected")
        .then_some(TerminalFact::ExtruderStall)
}

/// `// action:pause`, `// action:paused`, `// action:resume` and
/// `// action:resumed`.
fn host_action(text: &str) -> Option<TerminalFact> {
    let action = text
        .strip_prefix("//")?
        .trim_start()
        .strip_prefix("action:")?;
    match action.split_whitespace().next()? {
        "pause" | "paused" => Some(TerminalFact::PauseRequested),
        "resume" | "resumed" => Some(TerminalFact::ResumeRequested),
        _ => None,
    }
}

/// `busy: processing`, `busy: paused for user` and every other busy line.
fn busy(text: &str) -> Option<TerminalFact> {
    text.starts_with("busy:").then_some(TerminalFact::Busy)
}

/// The reply to `M114`: each axis named as a finite number.
fn position_report(text: &str) -> Option<TerminalFact> {
    let axis = |name: &str| {
        text.split_whitespace()
            .find_map(|word| word.strip_prefix(name))
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite())
    };
    Some(TerminalFact::Position(AxisPosition {
        x: axis("X:")?,
        y: axis("Y:")?,
        z: axis("Z:")?,
    }))
}
