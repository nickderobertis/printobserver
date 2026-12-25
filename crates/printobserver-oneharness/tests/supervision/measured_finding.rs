//! A turn handed a finding the server measured on its frame.
//!
//! The server measures two things on a check's frame against an earlier
//! check's: that the parts have not risen as planned, and that a part is off
//! its walls with its place empty. Either decides the matter, so while one
//! stands and the print runs, every answer given without a pause or cancel
//! carried out in the turn, and not escalating, is refused in the same
//! session, naming the finding — continue, watch and stop alike, each time.
//! After the third refusal the turn ends, its answer made an escalation by the
//! server, which is how an escalation reaches a person. A part measured as
//! moved that no second frame confirmed is the picture's to decide, and no
//! answer is refused for it.
//!
//! Each journey drives a real turn through the real `OneHarness`, its provider
//! process the deterministic responder, and an issuer standing in for the
//! core's: what it says of the turn's pause or cancel is what the core says
//! of a request policy took and the printer did, one policy refused, or one
//! the printer's server failed.

use std::sync::Arc;
use std::sync::Mutex;

use printobserver_oneharness::{
    FINDING_REFUSALS, MEASURED_HEADING, SERVER_ESCALATED, UNCONFIRMED_HEADING, finding_refusal,
};
use printobserver_supervisor_api::{
    MeasuredFinding, MeasuredFindingKind, NOT_CONFIRMED, SupervisorPort, TurnAccess, TurnOutcome,
    TurnPass, TurnSession,
};
use printobserver_types::{EventBody, PrintId, PrinterState, Timestamp};

use crate::support::{
    Fixture, HARNESS, Watch, block_on, config, event, generated_assessment_schema, in_turn, port,
    schema_read_lock, turn, unreadable,
};

/// An event to hang a turn off.
fn payload() -> EventBody {
    unreadable("the body was not JSON")
}

/// What the issuer says of the turn's pause or cancel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// None was asked for.
    NotAsked,
    /// One was asked for from the given run on and carried out: taken by
    /// policy and done by the printer.
    CarriedOutFrom(usize),
    /// One was asked for in the first run and policy refused it.
    RefusedByPolicy,
    /// One was asked for in the first run, policy took it, and the printer's
    /// server failed it.
    FailedAtThePrinter,
}

/// The core's issuer as a turn sees it: a pass per run, and what it says of the
/// turn's pause or cancel as each run starts.
#[derive(Debug)]
struct Issuer {
    /// What it says.
    stop: Stop,
    /// How many runs it has issued a pass to.
    runs: Mutex<usize>,
}

impl Issuer {
    fn of(stop: Stop) -> Arc<Self> {
        Arc::new(Self {
            stop,
            runs: Mutex::new(0),
        })
    }

    fn runs(&self) -> usize {
        *self.runs.lock().expect("the issuer holds")
    }
}

impl TurnAccess for Issuer {
    fn issue(
        &self,
        _session: &TurnSession,
    ) -> Result<TurnPass, printobserver_supervisor_api::SupervisorError> {
        let mut runs = self.runs.lock().expect("the issuer holds");
        *runs += 1;
        TurnPass::new(
            Some("127.0.0.1:8420".parse().expect("an address")),
            format!("a-turn-credential-{runs}"),
        )
    }

    fn asked_to_stop(&self) -> bool {
        self.stop != Stop::NotAsked
    }

    // A pause carried out in a run is known once that run has ended, which is
    // when the port next asks: by then the next run's pass is not yet issued.
    fn stop_carried_out(&self) -> bool {
        match self.stop {
            Stop::CarriedOutFrom(run) => self.runs() >= run,
            Stop::NotAsked | Stop::RefusedByPolicy | Stop::FailedAtThePrinter => false,
        }
    }
}

/// An answer of `disposition`, escalating or not, whose summary says which
/// answer it is.
fn answer(summary: &str, disposition: &str, escalating: bool) -> String {
    serde_json::json!({
        "summary": summary,
        "confidence": "high",
        "should_continue": disposition != "stop",
        "did": "looked at the three panels",
        "why": "the walls look clean in panel 2",
        "escalating": escalating,
        "disposition": disposition,
    })
    .to_string()
}

/// The finding a check of each kind is handed.
fn finding(kind: MeasuredFindingKind) -> MeasuredFinding {
    MeasuredFinding {
        kind,
        measured_against: "2026-09-28T09:15:00Z"
            .parse::<Timestamp>()
            .expect("an instant"),
        says: match kind {
            MeasuredFindingKind::StoppedGrowing => {
                "measured by the server against the check frame captured \
                 2026-09-28T09:15:00Z, 5.0 mm lower in the plan: the parts have not risen"
            }
            MeasuredFindingKind::PartMoved => {
                "measured by the server against the check frame captured \
                 2026-09-28T09:15:00Z: the part is off its walls and its place is empty"
            }
        }
        .to_owned(),
    }
}

/// What one turn answered, every prompt its runs were handed, and how many
/// runs it made.
struct Turned {
    outcome: TurnOutcome,
    prompts: Vec<String>,
}

/// One turn on a printing print, handed `found` when there is a finding, its
/// agent answering `answers` in turn and its issuer saying `stop`.
fn one_turn(
    tag: &str,
    found: Option<&MeasuredFinding>,
    printer: PrinterState,
    answers: &[&str],
    stop: Stop,
) -> Turned {
    let schemas = schema_read_lock();
    let fixture = Fixture::new(&format!("finding-{tag}"));
    let watch = Arc::new(Watch::default());
    let configured = config(
        &schemas,
        &fixture,
        HARNESS,
        &generated_assessment_schema(),
        in_turn("SID-FINDING", answers, &fixture.path("attempts")),
    );
    let supervisor = port(configured, &watch);
    let print_id = PrintId::new();
    let mut request = turn(print_id, event(print_id, payload()), None);
    request.situation.printer_state = Some(printer);
    request.situation.measured_finding = found.cloned();
    request.situation.image = Some("the three-panel check image, 1024x1848".to_owned());
    let issuer = Issuer::of(stop);
    let outcome = block_on(supervisor.run_turn(request, issuer.clone() as Arc<dyn TurnAccess>))
        .expect("the turn answers");
    let prompts: Vec<String> = watch
        .requests()
        .iter()
        .map(|run| run.prompt.first().expect("a prompt").clone())
        .collect();
    assert_eq!(issuer.runs(), prompts.len(), "every run was issued a pass");
    Turned { outcome, prompts }
}

const KINDS: [MeasuredFindingKind; 2] = [
    MeasuredFindingKind::StoppedGrowing,
    MeasuredFindingKind::PartMoved,
];

const DISPOSITIONS: [&str; 3] = ["continue", "watch", "stop"];

/// Assert that a turn refused every answer and ended escalated by the server,
/// naming the finding: the first run handed the turn's prompt, each later one
/// the refusal naming the disposition just given, and no run after the last.
fn refused_every_time_then_escalated(turned: &Turned, found: &MeasuredFinding, said: &[&str]) {
    assert_eq!(
        turned.prompts.len(),
        FINDING_REFUSALS,
        "the turn ends after its third refused answer: {:?}",
        turned.prompts
    );
    assert!(
        !turned.prompts[0].starts_with("Refused"),
        "the first run is the turn's own"
    );
    for (prompt, disposition) in turned.prompts[1..].iter().zip(said) {
        assert_eq!(
            prompt,
            &finding_refusal(found, disposition),
            "the refusal names the finding and the disposition refused"
        );
        assert!(
            prompt.contains(found.kind.name()) && prompt.contains(&found.says),
            "{prompt}"
        );
    }
    let assessment = &turned.outcome.assessment;
    assert!(
        assessment.escalating,
        "a person is told: the answer escalates"
    );
    assert!(
        assessment.why.starts_with(SERVER_ESCALATED)
            && assessment.why.contains(&found.says)
            && assessment.why.contains("the walls look clean in panel 2"),
        "the escalation says the server made it, the finding and the agent's own reason: {}",
        assessment.why
    );
}

/// Every answer past a finding of either kind, with no pause or cancel asked,
/// is refused naming the finding, whichever disposition — continue, watch or
/// stop — each time it is given; after the third the turn ends escalated by
/// the server.
#[test]
fn every_answer_past_a_finding_is_refused_until_the_server_escalates_it() {
    for kind in KINDS {
        let found = finding(kind);
        for disposition in DISPOSITIONS {
            let said = answer("the part looks fine", disposition, false);
            let turned = one_turn(
                &format!("{kind:?}-{disposition}"),
                Some(&found),
                PrinterState::Printing,
                &[&said, &said, &said, &said],
                Stop::NotAsked,
            );
            refused_every_time_then_escalated(&turned, &found, &[disposition, disposition]);
            assert_eq!(
                serde_json::to_value(turned.outcome.assessment.disposition).expect("JSON"),
                disposition
            );
        }
    }
}

/// An answer that changes its disposition from one refusal to the next is
/// refused naming each one it gave.
#[test]
fn a_refusal_names_whichever_disposition_was_last_given() {
    let found = finding(MeasuredFindingKind::StoppedGrowing);
    let turned = one_turn(
        "changing",
        Some(&found),
        PrinterState::Printing,
        &[
            &answer("fine", "continue", false),
            &answer("watching it", "watch", false),
            &answer("it should stop", "stop", false),
        ],
        Stop::NotAsked,
    );
    refused_every_time_then_escalated(&turned, &found, &["continue", "watch"]);
}

/// A pause or cancel the server carried out in the turn — in its first run,
/// or in the run after a refusal — is what an answer past a finding is held
/// to: whatever that answer's disposition, it is taken as the agent gave it.
#[test]
fn an_answer_after_a_pause_carried_out_is_taken() {
    for kind in KINDS {
        let found = finding(kind);
        for disposition in DISPOSITIONS {
            for (from, runs) in [(1, 1), (2, 2)] {
                let said = answer("paused for the finding", disposition, false);
                let turned = one_turn(
                    &format!("carried-{kind:?}-{disposition}-{from}"),
                    Some(&found),
                    PrinterState::Printing,
                    &[&said, &said, &said],
                    Stop::CarriedOutFrom(from),
                );
                assert_eq!(turned.prompts.len(), runs, "{kind:?} {disposition} {from}");
                assert!(!turned.outcome.assessment.escalating);
                assert_eq!(
                    turned.outcome.assessment.why,
                    "the walls look clean in panel 2"
                );
            }
        }
    }
}

/// An escalating answer hands the decision to a person and is taken at once,
/// whatever its disposition, as the agent gave it.
#[test]
fn an_escalating_answer_is_taken_and_reaches_the_person() {
    for kind in KINDS {
        let found = finding(kind);
        for disposition in DISPOSITIONS {
            let said = answer("a person must look", disposition, true);
            let turned = one_turn(
                &format!("escalating-{kind:?}-{disposition}"),
                Some(&found),
                PrinterState::Printing,
                &[&said],
                Stop::NotAsked,
            );
            assert_eq!(turned.prompts.len(), 1, "an escalation is not refused");
            assert!(turned.outcome.assessment.escalating);
            assert_eq!(
                turned.outcome.assessment.why,
                "the walls look clean in panel 2"
            );
        }
    }
}

/// A pause asked for and refused by policy, or one the printer's server
/// failed, stopped nothing: every answer after it is refused as though none
/// was asked, and the third refusal still escalates.
#[test]
fn an_answer_after_a_pause_refused_or_failed_is_still_refused() {
    for stop in [Stop::RefusedByPolicy, Stop::FailedAtThePrinter] {
        for kind in KINDS {
            let found = finding(kind);
            for disposition in DISPOSITIONS {
                let said = answer("asked for a pause", disposition, false);
                let turned = one_turn(
                    &format!("{stop:?}-{kind:?}-{disposition}"),
                    Some(&found),
                    PrinterState::Printing,
                    &[&said, &said, &said],
                    stop,
                );
                refused_every_time_then_escalated(&turned, &found, &[disposition, disposition]);
            }
        }
    }
}

/// With no finding, no answer is refused for one: a continue or watch is
/// taken at once, and a print not printing is never held to a finding.
#[test]
fn with_no_finding_or_no_print_running_nothing_is_refused_for_one() {
    for disposition in ["continue", "watch"] {
        let said = answer("the walls are clean", disposition, false);
        let turned = one_turn(
            &format!("none-{disposition}"),
            None,
            PrinterState::Printing,
            &[&said, &said],
            Stop::NotAsked,
        );
        assert_eq!(turned.prompts.len(), 1, "{disposition}");
        assert!(!turned.outcome.assessment.escalating);
    }
    let found = finding(MeasuredFindingKind::StoppedGrowing);
    let said = answer("paused already", "continue", false);
    let turned = one_turn(
        "paused-print",
        Some(&found),
        PrinterState::Paused,
        &[&said, &said],
        Stop::NotAsked,
    );
    assert_eq!(turned.prompts.len(), 1, "a paused print is not held to it");
}

/// The finding is the first section the turn is given, under a heading
/// saying the eye does not overrule it, ahead of the event, the situation and
/// the image's line, and apart from that line; a turn with no finding is
/// given no such section and its situation says nothing of one.
#[test]
fn the_finding_comes_first_apart_from_the_image_line() {
    let found = finding(MeasuredFindingKind::PartMoved);
    let said = answer("a person must look", "stop", true);
    let turned = one_turn(
        "first",
        Some(&found),
        PrinterState::Printing,
        &[&said],
        Stop::NotAsked,
    );
    let prompt = &turned.prompts[0];
    let section = format!(
        "{MEASURED_HEADING}\n\n{}: {}.\n",
        found.kind.name(),
        found.says
    );
    let finding_at = prompt
        .find(&section)
        .unwrap_or_else(|| panic!("the turn is not handed the finding first:\n{prompt}"));
    let event_at = prompt.find("## The event").expect("the event");
    let image_at = prompt.find("\"image\"").expect("the image line");
    assert!(
        finding_at < event_at && event_at < image_at,
        "the finding is not first:\n{prompt}"
    );
    assert_eq!(
        prompt.matches(&found.says).count(),
        1,
        "the finding is said once, apart from the situation:\n{prompt}"
    );

    let quiet = answer("the walls are clean", "continue", false);
    let turned = one_turn(
        "none-first",
        None,
        PrinterState::Printing,
        &[&quiet],
        Stop::NotAsked,
    );
    let prompt = &turned.prompts[0];
    assert!(
        !prompt.contains(MEASURED_HEADING) && !prompt.contains("measured_finding"),
        "a turn with no finding is told something of one:\n{prompt}"
    );
}

/// A finding no second frame confirmed comes first too, under a heading leaving
/// it to the picture, and whatever the agent then answers is taken.
#[test]
fn an_unconfirmed_finding_is_left_to_the_picture() {
    let found = MeasuredFinding {
        says: format!("{NOT_CONFIRMED}: look at the picture again and judge it"),
        ..finding(MeasuredFindingKind::PartMoved)
    };
    for disposition in ["continue", "watch"] {
        let said = answer("the part is in its place", disposition, false);
        let turned = one_turn(
            &format!("unconfirmed-{disposition}"),
            Some(&found),
            PrinterState::Printing,
            &[&said, &said],
            Stop::NotAsked,
        );
        assert_eq!(turned.prompts.len(), 1, "{disposition} is refused");
        assert!(!turned.outcome.assessment.escalating);
        let prompt = &turned.prompts[0];
        let section = format!(
            "{UNCONFIRMED_HEADING}\n\n{}: {}.\n",
            found.kind.name(),
            found.says
        );
        let finding_at = prompt.find(&section).expect("the finding is handed");
        assert!(finding_at < prompt.find("## The event").expect("the event"));
        assert!(!prompt.contains(MEASURED_HEADING), "{prompt}");
    }
}
