//! The committed prompt template, and the seven slots one turn fills.
//!
//! The template is the whole of what a prompt may say. This module fills its
//! slots and composes nothing beside them, which is why a rule about what the
//! agent may be told is a rule about one committed file rather than about code
//! spread over a turn.

use core::fmt;

/// The slot the triggering event is written into.
pub const EVENT_SLOT: &str = "{{event}}";
/// The slot what the supervisor knew about the moment the turn began is
/// written into.
pub const SITUATION_SLOT: &str = "{{situation}}";
/// The slot the print's facts — its context as it was when the turn began — are
/// written into.
pub const FACTS_SLOT: &str = "{{facts}}";
/// The slot the command that reads the print's context is written into.
pub const CONTEXT_COMMAND_SLOT: &str = "{{context_command}}";
/// The slot the actor document the agent names itself by, in the session the
/// turn runs in, is written into.
pub const ACTOR_SLOT: &str = "{{actor}}";
/// The slot the usage of each command the turn may run is written into.
pub const COMMANDS_SLOT: &str = "{{commands}}";

/// The slot the server's measured finding is written into, ahead of
/// everything else the turn is given: a section of its own when a finding
/// stands, and nothing at all when none does.
pub const MEASURED_SLOT: &str = "{{measured}}";

/// The heading a measured finding is written under, saying that it decides
/// the matter rather than the eye.
pub const MEASURED_HEADING: &str = "## Measured by the server: not for the eye to overrule";

/// The heading a finding no second frame confirmed is written under: the
/// picture decides that one.
pub const UNCONFIRMED_HEADING: &str = "## Measured by the server, unconfirmed: judge the picture";

/// Every slot the template declares, and there is no other.
pub const SLOTS: [&str; 7] = [
    MEASURED_SLOT,
    EVENT_SLOT,
    SITUATION_SLOT,
    FACTS_SLOT,
    CONTEXT_COMMAND_SLOT,
    ACTOR_SLOT,
    COMMANDS_SLOT,
];

/// Why a file is not the prompt template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateError {
    /// A slot the template must declare is absent.
    SlotMissing {
        /// The slot that is absent.
        slot: &'static str,
    },
    /// A slot the template must declare once is declared more than once.
    SlotRepeated {
        /// The slot that is repeated.
        slot: &'static str,
    },
}

impl fmt::Display for TemplateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SlotMissing { slot } => {
                write!(formatter, "the prompt template declares no {slot} slot")
            }
            Self::SlotRepeated { slot } => {
                write!(
                    formatter,
                    "the prompt template declares {slot} more than once"
                )
            }
        }
    }
}

impl core::error::Error for TemplateError {}

/// What one turn writes into each of the template's slots.
#[derive(Debug, Clone, Copy)]
pub struct Filling<'a> {
    /// The server's measured finding's section, or nothing.
    pub measured: &'a str,
    /// The triggering event.
    pub event: &'a str,
    /// The situation.
    pub situation: &'a str,
    /// The print's facts.
    pub facts: &'a str,
    /// The context command.
    pub context_command: &'a str,
    /// The actor the agent names itself by.
    pub actor: &'a str,
    /// The usage lines of the commands the turn may run.
    pub commands: &'a str,
}

/// The committed template, read once and filled per turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptTemplate {
    /// The literal text between the slots, in the order the template writes
    /// them: one more segment than there are slots.
    segments: Vec<String>,
    /// The slots, in the order the template writes them.
    order: Vec<&'static str>,
}

impl PromptTemplate {
    /// Read a template, requiring each slot exactly once.
    ///
    /// # Errors
    ///
    /// Returns [`TemplateError`] when a slot is absent or repeated.
    pub fn parse(text: &str) -> Result<Self, TemplateError> {
        let mut positions: Vec<(usize, &'static str)> = Vec::with_capacity(SLOTS.len());
        for slot in SLOTS {
            let mut found = text.match_indices(slot);
            let Some((at, _)) = found.next() else {
                return Err(TemplateError::SlotMissing { slot });
            };
            if found.next().is_some() {
                return Err(TemplateError::SlotRepeated { slot });
            }
            positions.push((at, slot));
        }
        positions.sort_unstable();

        let mut segments = Vec::with_capacity(positions.len() + 1);
        let mut order = Vec::with_capacity(positions.len());
        let mut cursor = 0;
        for (at, slot) in positions {
            segments.push(text[cursor..at].to_owned());
            order.push(slot);
            cursor = at + slot.len();
        }
        segments.push(text[cursor..].to_owned());
        Ok(Self { segments, order })
    }

    /// The prompt for one turn: this template, with its seven slots filled and
    /// nothing else.
    ///
    /// Every slot is filled in one pass over the template's own segments, so
    /// text a filling happens to carry is never read back as a slot.
    #[must_use]
    pub fn fill(&self, filling: &Filling<'_>) -> String {
        let mut filled = String::new();
        for (index, segment) in self.segments.iter().enumerate() {
            filled.push_str(segment);
            match self.order.get(index) {
                Some(&MEASURED_SLOT) => filled.push_str(filling.measured),
                Some(&EVENT_SLOT) => filled.push_str(filling.event),
                Some(&SITUATION_SLOT) => filled.push_str(filling.situation),
                Some(&FACTS_SLOT) => filled.push_str(filling.facts),
                Some(&CONTEXT_COMMAND_SLOT) => filled.push_str(filling.context_command),
                Some(&ACTOR_SLOT) => filled.push_str(filling.actor),
                Some(&COMMANDS_SLOT) => filled.push_str(filling.commands),
                Some(_) | None => {}
            }
        }
        filled
    }
}
