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
//! touches nothing else. Of the lines `OctoPrint` writes itself, these are
//! read: a chamber command it sent ([`sent_chamber_command`]); a speed, a
//! flow, a nozzle target or input shaping it sent ([`sent_setting`]); the
//! firmware's own pause and resume it sent; and any setting or chamber command
//! it dropped rather than send ([`dropped_command`]). A line nothing reads — any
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
//!   command and passes on from any client sending the line itself; a flow is
//!   `M221 S<percent>`, which it sends for its own flowrate command; a nozzle
//!   target is `M104 S<celsius>`, with `T<tool>` before it on a printer of
//!   more than one tool, and its waiting form `M109 S<c>` or `M109 R<c>`;
//! * input shaping is `M593`, naming its axis as a bare `X` or `Y` and giving
//!   its type as `T<number>`, its frequency as `F<hertz>` and its damping as
//!   `D<ratio>`;
//! * the firmware's own pause is `M601` and its own resume `M602`, which
//!   `OctoPrint` sends when its pause and resume scripts carry them. The
//!   firmware acknowledges `M602` at once and says `// action:resume` only once
//!   it has heated up, moved back over the print and is printing again;
//! * `OctoPrint` shows a line it sent as `Send: `, numbered and checksummed
//!   while it prints a file — `Send: N1234 M141 S35*91` — and one it would not
//!   send as `Not sending "M141 S35", printer profile has no heated chamber`,
//!   under a `Warn: ` of its own.

use printobserver_printer_api::{
    AxisPosition, ChamberCommand, ChamberFanMode, CommandSent, HeaterReading, InputShaping,
    SettingCommand, ShapedAxis, TemperatureReport, TerminalFact,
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
/// the host did with a command it reads; nothing for a line it says nothing
/// about.
#[must_use]
pub fn fact_of(line: &str) -> Option<TerminalFact> {
    if let Some(sent) = line.strip_prefix(SENT) {
        return sent_chamber_command(sent)
            .or_else(|| sent_setting(sent))
            .or_else(|| sent_firmware_pause_or_resume(sent));
    }
    let Some(received) = line.strip_prefix(RECEIVED) else {
        return dropped_command(line);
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

/// A speed, a flow, a nozzle target or input shaping `OctoPrint` shows it
/// sent, with the `Send: ` taken off.
fn sent_setting(text: &str) -> Option<TerminalFact> {
    Some(TerminalFact::Setting {
        command: setting_command(text)?,
        sent: CommandSent::Sent,
    })
}

/// The firmware's own pause, `M601`, or its own resume, `M602`, which
/// `OctoPrint` shows it sent.
fn sent_firmware_pause_or_resume(text: &str) -> Option<TerminalFact> {
    let (code, _) = command_words(text)?;
    match code.as_str() {
        "M601" => Some(TerminalFact::FirmwarePauseSent),
        "M602" => Some(TerminalFact::FirmwareResumeSent),
        _ => None,
    }
}

/// A command line's code, upper-cased, and its words after it: a line number
/// before it and a checksum after it are no part of it.
fn command_words(line: &str) -> Option<(String, Vec<&str>)> {
    let line = line.trim();
    let line = line.split_once('*').map_or(line, |(command, _)| command);
    let line = line.split_once(';').map_or(line, |(command, _)| command);
    let mut words = line.split_whitespace().peekable();
    if words
        .peek()
        .is_some_and(|word| word.starts_with('N') && word[1..].parse::<u64>().is_ok())
    {
        words.next();
    }
    let code = words.next()?.to_ascii_uppercase();
    Some((code, words.collect()))
}

/// The finite number one letter of a command's words gives, when it gives one.
fn letter_value(words: &[&str], letter: char) -> Option<f64> {
    words.iter().find_map(|word| {
        let mut chars = word.chars();
        (chars.next()?.eq_ignore_ascii_case(&letter))
            .then(|| chars.as_str().parse::<f64>().ok())
            .flatten()
            .filter(|value| value.is_finite())
    })
}

/// Whether one letter stands alone among a command's words.
fn letter_flag(words: &[&str], letter: char) -> bool {
    words
        .iter()
        .any(|word| word.len() == 1 && word.starts_with(letter))
}

/// What one command line sets of the speed, the flow, a nozzle's target or
/// input shaping, when it sets any of them.
fn setting_command(line: &str) -> Option<SettingCommand> {
    let (code, words) = command_words(line)?;
    match code.as_str() {
        "M220" => Some(SettingCommand::Speed {
            percent: letter_value(&words, 'S').filter(|value| *value > 0.0)?,
        }),
        "M221" => Some(SettingCommand::Flow {
            percent: letter_value(&words, 'S').filter(|value| *value > 0.0)?,
        }),
        "M104" | "M109" => {
            let target_c = letter_value(&words, 'S').or_else(|| {
                (code == "M109")
                    .then(|| letter_value(&words, 'R'))
                    .flatten()
            })?;
            let tool = letter_value(&words, 'T').map_or(0.0, f64::trunc);
            Some(SettingCommand::NozzleTarget {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "a tool number is a small whole number, truncated above"
                )]
                tool: tool as i64,
                target_c,
            })
        }
        "M593" => {
            let axis = if letter_flag(&words, 'X') {
                Some(ShapedAxis::X)
            } else if letter_flag(&words, 'Y') {
                Some(ShapedAxis::Y)
            } else {
                None
            };
            let shaper = letter_value(&words, 'T')
                .filter(|value| (0.0..=f64::from(u8::MAX)).contains(value))
                .and_then(|value| format!("{:.0}", value.trunc()).parse::<u8>().ok());
            Some(SettingCommand::InputShaping(InputShaping {
                axis,
                shaper,
                frequency_hz: letter_value(&words, 'F'),
                damping: letter_value(&words, 'D'),
            }))
        }
        _ => None,
    }
}

/// A command this reader reads that `OctoPrint` says it would not send, and
/// why: `Not sending "M141 S35", printer profile has no heated chamber`.
fn dropped_command(line: &str) -> Option<TerminalFact> {
    let line = line.trim();
    let line = line.strip_prefix(WARNING).map_or(line, str::trim_start);
    let quoted = line
        .strip_prefix(NOT_SENDING)?
        .trim_start()
        .strip_prefix('"')?;
    let (command, rest) = quoted.split_once('"')?;
    let why = rest.trim_start_matches(',').trim();
    let sent = CommandSent::Dropped {
        why: if why.is_empty() {
            "OctoPrint gave no reason".to_owned()
        } else {
            why.to_owned()
        },
    };
    if let Some(chamber) = chamber_command(command) {
        return Some(TerminalFact::Chamber {
            command: chamber,
            sent,
        });
    }
    Some(TerminalFact::Setting {
        command: setting_command(command)?,
        sent,
    })
}

/// What one command line asks of the chamber, when it is a chamber command:
/// a line number before it and a checksum after it are no part of it.
fn chamber_command(line: &str) -> Option<ChamberCommand> {
    let (code, words) = command_words(line)?;
    let value = |letter: char| letter_value(&words, letter);
    let flag = |letter: char| letter_flag(&words, letter);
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
