//! The one place a terminal line becomes a fact.
//!
//! `OctoPrint` shows every line its printer sends it on the push socket's
//! terminal, prefixed `Recv: `, and every line it sends prefixed `Send: `.
//! What a line *means* is the firmware's wording, and this module is the only
//! place in the workspace that knows it: everything above the printer port
//! reads a [`TerminalFact`] and never a line.
//!
//! Each kind of received line is one [`LineKind`] in [`LINE_KINDS`], tried in
//! order, so a reader needing another kind of line adds one entry there and
//! touches nothing else. Of the lines `OctoPrint` writes itself, three are
//! read: a chamber command it sent ([`sent_chamber_command`]), one it dropped
//! rather than send ([`dropped_chamber_command`]), and a speed it sent
//! ([`sent_speed`]). A line nothing reads — any
//! other sent command, an `ok`, a temperature report naming neither the
//! chamber nor the heatbreak, or a line of a kind not yet read at all — is no
//! fact, and is never an error: the firmware's own chatter is not this
//! program's to refuse.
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
//! * the reply to `M114` states each axis, `X:202.00 Y:-13.00 Z:69.20 E:0.00`;
//! * a temperature report states each heater as its temperature, a slash and
//!   its target — `T:250.85/250.00 B:84.91/85.00 X:50.19/36.00` — where `X:`
//!   is the heatbreak, and the chamber's temperature alone as `C@:41.50`, with
//!   no target: the firmware's own `M105` reply and its automatic reports
//!   both spell it so, the reply after `ok`;
//! * a chamber target is `M141 S<celsius>` and its waiting form `M191 S<c>` or
//!   `M191 R<c>`; the chamber's fans are fan 3, `M106 P3 S<0–255>` holding them
//!   at a speed, `M106 P3 R` handing them back to the firmware and `M107 P3`
//!   stopping them;
//! * a speed is `M220 S<percent>`, which `OctoPrint` sends for its own feedrate
//!   command and passes on from any client sending the line itself;
//! * `OctoPrint` shows a line it sent as `Send: `, numbered and checksummed
//!   while it prints a file — `Send: N1234 M141 S35*91` — and one it would not
//!   send as `Not sending "M141 S35", printer profile has no heated chamber`,
//!   under a `Warn: ` of its own.

use printobserver_printer_api::{
    AxisPosition, ChamberCommand, ChamberFanMode, CommandSent, HeaterReading, TemperatureReport,
    TerminalFact,
};

/// The prefix `OctoPrint` shows a line the printer sent with.
const RECEIVED: &str = "Recv:";

/// The prefix `OctoPrint` shows a line it sent the printer with.
const SENT: &str = "Send:";

/// The prefix `OctoPrint` gives a warning of its own.
const WARNING: &str = "Warn:";

/// What `OctoPrint` says of a line it would not send, before the line itself
/// in double quotes.
const NOT_SENDING: &str = "Not sending";

/// The fan number the chamber's fans answer to.
const CHAMBER_FAN: f64 = 3.0;

/// A fan command's full speed, which `S` counts up to.
const FAN_FULL_SCALE: f64 = 255.0;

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
pub const LINE_KINDS: [LineKind; 5] = [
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
        name: "temperature report",
        read: temperature_report,
    },
    LineKind {
        name: "position report",
        read: position_report,
    },
];

/// What one terminal line, as `OctoPrint` shows it, says the printer did or
/// the host did with a chamber command; nothing for a line it says nothing
/// about.
#[must_use]
pub fn fact_of(line: &str) -> Option<TerminalFact> {
    if let Some(sent) = line.strip_prefix(SENT) {
        return sent_chamber_command(sent).or_else(|| sent_speed(sent));
    }
    let Some(received) = line.strip_prefix(RECEIVED) else {
        return dropped_chamber_command(line);
    };
    let received = received.trim();
    let text = received.strip_prefix(ECHO).map_or(received, str::trim);
    LINE_KINDS.iter().find_map(|kind| (kind.read)(text))
}

/// A chamber command `OctoPrint` shows it sent, with the `Send: ` taken off.
fn sent_chamber_command(text: &str) -> Option<TerminalFact> {
    Some(TerminalFact::Chamber {
        command: chamber_command(text)?,
        sent: CommandSent::Sent,
    })
}

/// A speed `OctoPrint` shows it sent, `M220 S<percent>`, with the `Send: `
/// taken off: a line number before it and a checksum after it are no part of
/// it.
fn sent_speed(text: &str) -> Option<TerminalFact> {
    let text = text.trim();
    let text = text.split_once('*').map_or(text, |(command, _)| command);
    let mut words = text.split_whitespace().peekable();
    if words
        .peek()
        .is_some_and(|word| word.starts_with('N') && word[1..].parse::<u64>().is_ok())
    {
        words.next();
    }
    if !words.next()?.eq_ignore_ascii_case("M220") {
        return None;
    }
    let percent = words.find_map(|word| {
        let mut chars = word.chars();
        chars
            .next()?
            .eq_ignore_ascii_case(&'S')
            .then(|| chars.as_str().parse::<f64>().ok())
            .flatten()
            .filter(|value| value.is_finite() && *value > 0.0)
    })?;
    Some(TerminalFact::SpeedSent { percent })
}

/// A chamber command `OctoPrint` says it would not send, and why:
/// `Not sending "M141 S35", printer profile has no heated chamber`.
fn dropped_chamber_command(line: &str) -> Option<TerminalFact> {
    let line = line.trim();
    let line = line.strip_prefix(WARNING).map_or(line, str::trim_start);
    let quoted = line
        .strip_prefix(NOT_SENDING)?
        .trim_start()
        .strip_prefix('"')?;
    let (command, rest) = quoted.split_once('"')?;
    let why = rest.trim_start_matches(',').trim();
    Some(TerminalFact::Chamber {
        command: chamber_command(command)?,
        sent: CommandSent::Dropped {
            why: if why.is_empty() {
                "OctoPrint gave no reason".to_owned()
            } else {
                why.to_owned()
            },
        },
    })
}

/// What one command line asks of the chamber, when it is a chamber command:
/// a line number before it and a checksum after it are no part of it.
fn chamber_command(line: &str) -> Option<ChamberCommand> {
    let line = line.trim();
    let line = line.split_once('*').map_or(line, |(command, _)| command);
    let mut words = line.split_whitespace().peekable();
    if words
        .peek()
        .is_some_and(|word| word.starts_with('N') && word[1..].parse::<u64>().is_ok())
    {
        words.next();
    }
    let code = words.next()?.to_ascii_uppercase();
    let words: Vec<&str> = words.collect();
    let value = |letter: char| {
        words.iter().find_map(|word| {
            let mut chars = word.chars();
            (chars.next()?.eq_ignore_ascii_case(&letter))
                .then(|| chars.as_str().parse::<f64>().ok())
                .flatten()
                .filter(|value| value.is_finite())
        })
    };
    let flag = |letter: char| {
        words
            .iter()
            .any(|word| word.len() == 1 && word.starts_with(letter))
    };
    match code.as_str() {
        "M141" => Some(ChamberCommand::Target {
            target_c: value('S')?,
        }),
        "M191" => Some(ChamberCommand::Target {
            target_c: value('S').or_else(|| value('R'))?,
        }),
        "M106" if value('P') == Some(CHAMBER_FAN) => {
            let mode = if flag('R') {
                ChamberFanMode::Automatic
            } else {
                let speed = value('S').unwrap_or(FAN_FULL_SCALE);
                ChamberFanMode::Percent {
                    percent: (speed.clamp(0.0, FAN_FULL_SCALE) / FAN_FULL_SCALE * 100.0).round(),
                }
            };
            Some(ChamberCommand::Fans { mode })
        }
        "M107" if value('P') == Some(CHAMBER_FAN) => Some(ChamberCommand::Fans {
            mode: ChamberFanMode::Percent { percent: 0.0 },
        }),
        _ => None,
    }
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

/// A temperature report naming the chamber, the heatbreak or both, alone or
/// after the `ok` of an `M105`: the tool's own `T:` pair is what says it is a
/// report, which keeps the heatbreak's `X:` apart from a position's.
fn temperature_report(text: &str) -> Option<TerminalFact> {
    let text = text.strip_prefix("ok").map_or(text, str::trim_start);
    let words: Vec<&str> = text.split_whitespace().collect();
    let pair_of = |name: &str| {
        words.iter().find_map(|word| {
            let (actual, target) = word.strip_prefix(name)?.split_once('/')?;
            let actual = actual.trim().parse::<f64>().ok()?;
            let target = target.trim().parse::<f64>().ok()?;
            (actual.is_finite() && target.is_finite()).then_some((actual, target))
        })
    };
    pair_of("T:")?;
    let heatbreak = pair_of("X:").map(|(actual_c, target_c)| HeaterReading { actual_c, target_c });
    let chamber_actual_c = words.iter().find_map(|word| {
        word.strip_prefix("C@:")?
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
    });
    (heatbreak.is_some() || chamber_actual_c.is_some()).then_some(TerminalFact::Temperatures(
        TemperatureReport {
            chamber_actual_c,
            heatbreak,
        },
    ))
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
