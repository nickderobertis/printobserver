//! A stand-in for the firmware behind the scripted `OctoPrint`, as it behaves
//! at an extruder stall.
//!
//! This is a model written from Prusa's public firmware source (v6.8.1:
//! `marlin_server.cpp`, `pause.cpp`, `safety_timer.cpp`). It is not a recording.
//! It is a state machine and does no I/O. A journey hands it what `OctoPrint`
//! was sent and publishes what it reports, so every transition here is one the
//! firmware takes rather than one a journey sets by hand:
//!
//! - **At its stall screen it runs nothing it is sent.** A pause, a resume, a
//!   heat or a line of G-code that arrives there, or that was still waiting to
//!   run as the printer stalled, is queued behind the screen.
//! - **Its heater timeout drops the nozzle target to 0 C**, and the nozzle
//!   cools.
//! - **On Continue it puts back the nozzle target it had** when it stalled and
//!   heats up without moving. Once warm it runs what was queued, in order. A
//!   queued pause then holds the print, unmoved, in `OctoPrint`'s `Paused`.
//! - **A resume of that pause heats back up to the target it paused at**
//!   before the head moves, even after a heater timeout.
//! - **It moves only while it prints**, and it records the nozzle's reading
//!   and its target at every move.

/// How far one move takes the job through the file, in bytes.
pub const MOVE_BYTES: i64 = 300;

/// How much the nozzle warms in one step, in degrees Celsius.
pub const WARM_STEP_C: f64 = 15.0;

/// What the nozzle cools to once its heater is off, in degrees Celsius.
pub const COOLED_C: f64 = 150.0;

/// One thing `OctoPrint` passed on to the firmware.
#[derive(Clone, Debug, PartialEq)]
pub enum Sent {
    /// `OctoPrint`'s pause.
    Pause,
    /// `OctoPrint`'s resume.
    Resume,
    /// A tool target, in degrees Celsius.
    Heat(f64),
    /// A line through `OctoPrint`'s command endpoint.
    Gcode(String),
}

/// What the firmware will do once it is warm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    /// Run what queued behind the stall screen, then print on.
    LeaveTheStall,
    /// Print on from its own pause.
    LeaveThePause,
}

/// What the firmware is doing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// Printing; it runs what it is sent at its next move.
    Printing,
    /// Parked at its stall screen, waiting for Continue.
    StallScreen,
    /// Heating back up without moving, then doing `Then`.
    Reheating(Then),
    /// Holding the print in its own pause, which `OctoPrint` reports as
    /// `Paused`.
    Paused,
}

/// One move: the nozzle's reading and its target when the firmware made it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Move {
    /// What the nozzle read, in degrees Celsius.
    pub nozzle_c: f64,
    /// The nozzle's target, in degrees Celsius.
    pub target_c: f64,
}

/// The stand-in firmware.
#[derive(Debug)]
pub struct Firmware {
    /// What it is doing.
    pub phase: Phase,
    /// Where the job is in the file.
    pub position: i64,
    /// The nozzle's target now.
    pub target_c: f64,
    /// What the nozzle reads now.
    pub nozzle_c: f64,
    /// The target it puts back on Continue or on a resume.
    restore_c: f64,
    /// What it was sent while printing and runs at its next move.
    pending: Vec<Sent>,
    /// What it was sent, or still had to run, while its stall screen held
    /// the print.
    pub queued: Vec<Sent>,
    /// Everything it ran, in order.
    pub ran: Vec<Sent>,
    /// Every move it made.
    pub moves: Vec<Move>,
    /// How many of `OctoPrint`'s job requests it has taken.
    seen_jobs: usize,
    /// How many of `OctoPrint`'s tool-target requests it has taken.
    seen_heats: usize,
    /// How many of `OctoPrint`'s command lines it has taken.
    seen_lines: usize,
}

impl Firmware {
    /// A firmware printing at `position` with its nozzle warm at `target_c`.
    pub fn printing(position: i64, target_c: f64) -> Self {
        Self {
            phase: Phase::Printing,
            position,
            target_c,
            nozzle_c: target_c,
            restore_c: target_c,
            pending: Vec::new(),
            queued: Vec::new(),
            ran: Vec::new(),
            moves: Vec::new(),
            seen_jobs: 0,
            seen_heats: 0,
            seen_lines: 0,
        }
    }

    /// What `OctoPrint` says of the job while the firmware is in this state.
    pub fn octoprint_state(&self) -> &'static str {
        let pause_waits = |sent: &[Sent]| sent.contains(&Sent::Pause);
        match self.phase {
            Phase::Paused => "Paused",
            Phase::Printing if pause_waits(&self.pending) => "Pausing",
            Phase::StallScreen | Phase::Reheating(Then::LeaveTheStall)
                if pause_waits(&self.queued) =>
            {
                "Pausing"
            }
            _ => "Printing",
        }
    }

    /// Take what `OctoPrint` passed on since the last look: its job requests,
    /// how many tool-target requests it has had, with tool 0's target as the
    /// last one set it, and its command lines.
    pub fn receives(
        &mut self,
        job_requests: &[printobserver_types::serde_json::Value],
        heats: usize,
        heated_to_c: f64,
        lines: &[(String, bool)],
    ) {
        let mut sent = Vec::new();
        for request in job_requests.iter().skip(self.seen_jobs) {
            match (request["command"].as_str(), request["action"].as_str()) {
                (Some("pause"), Some("resume")) => sent.push(Sent::Resume),
                (Some("pause"), _) => sent.push(Sent::Pause),
                _ => {}
            }
        }
        self.seen_jobs = job_requests.len();
        for _ in self.seen_heats..heats {
            sent.push(Sent::Heat(heated_to_c));
        }
        self.seen_heats = heats;
        for (line, _) in lines.iter().skip(self.seen_lines) {
            sent.push(Sent::Gcode(line.clone()));
        }
        self.seen_lines = lines.len();
        for one in sent {
            self.takes(one);
        }
    }

    /// Take one thing it was sent, as its state allows.
    fn takes(&mut self, sent: Sent) {
        match self.phase {
            Phase::StallScreen | Phase::Reheating(Then::LeaveTheStall) => self.queued.push(sent),
            Phase::Printing | Phase::Reheating(Then::LeaveThePause) => self.pending.push(sent),
            Phase::Paused => match sent {
                Sent::Resume => {
                    self.ran.push(Sent::Resume);
                    self.target_c = self.restore_c;
                    self.phase = Phase::Reheating(Then::LeaveThePause);
                }
                other => self.runs(other),
            },
        }
    }

    /// Run one thing it was sent.
    fn runs(&mut self, sent: Sent) {
        match &sent {
            Sent::Pause if self.phase != Phase::Paused => {
                self.restore_c = self.target_c;
                self.phase = Phase::Paused;
            }
            Sent::Heat(celsius) => self.target_c = *celsius,
            Sent::Pause | Sent::Resume | Sent::Gcode(_) => {}
        }
        self.ran.push(sent);
    }

    /// The extruder stalls: the firmware parks at its screen, and what it had
    /// not run yet stays behind that screen.
    pub fn stalls(&mut self) {
        assert_eq!(self.phase, Phase::Printing, "only a printing job stalls");
        self.restore_c = self.target_c;
        self.queued.append(&mut self.pending);
        self.phase = Phase::StallScreen;
    }

    /// Its heater timeout: the nozzle target drops to 0 C and the nozzle cools.
    pub fn heater_times_out(&mut self) {
        assert!(
            matches!(self.phase, Phase::StallScreen | Phase::Paused),
            "the heater times out only while the firmware waits, not {:?}",
            self.phase
        );
        self.target_c = 0.0;
        self.nozzle_c = COOLED_C;
    }

    /// A person presses Continue at the stall screen: the firmware puts its
    /// nozzle target back and starts to heat.
    pub fn continue_pressed(&mut self) {
        assert_eq!(
            self.phase,
            Phase::StallScreen,
            "Continue is on the stall screen"
        );
        self.target_c = self.restore_c;
        self.phase = Phase::Reheating(Then::LeaveTheStall);
    }

    /// One step of the firmware's own time.
    pub fn steps(&mut self) {
        match self.phase {
            Phase::StallScreen | Phase::Paused => {}
            Phase::Reheating(then) => {
                self.nozzle_c = (self.nozzle_c + WARM_STEP_C).min(self.target_c);
                if self.nozzle_c >= self.target_c {
                    self.phase = Phase::Printing;
                    if then == Then::LeaveTheStall {
                        for sent in core::mem::take(&mut self.queued) {
                            self.runs(sent);
                        }
                    }
                }
            }
            Phase::Printing => {
                for sent in core::mem::take(&mut self.pending) {
                    self.runs(sent);
                }
                if self.phase == Phase::Printing {
                    self.moves.push(Move {
                        nozzle_c: self.nozzle_c,
                        target_c: self.target_c,
                    });
                    self.position += MOVE_BYTES;
                }
            }
        }
    }

    /// Every move it made with the nozzle below its target or its heater off.
    pub fn moves_below_target(&self) -> Vec<Move> {
        self.moves
            .iter()
            .copied()
            .filter(|one| one.nozzle_c < one.target_c || one.target_c <= 0.0)
            .collect()
    }
}
