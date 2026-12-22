//! The port composes nothing of its own into a turn.
//!
//! The prompt is the committed template with its slots filled and nothing
//! else, and the system prompt is the prose of the skill file at the configured
//! path rather than text this crate carries.

use std::fs;
use std::sync::Arc;

use oneharness_core::domain::structured::{self, Schema};

use printobserver_oneharness::{
    ACTOR_SLOT, AgentCommand, COMMANDS_SLOT, CONTEXT_COMMAND_SLOT, EVENT_SLOT, FACTS_SLOT,
    MEASURED_SLOT, OneharnessSupervisor, SITUATION_SLOT, SLOTS, TOOL_FRAMING, UnclosedFrontmatter,
    skill_prose,
};
use printobserver_supervisor_api::{SupervisorError, SupervisorPort, TurnRequest, TurnSituation};
use printobserver_types::{EventId, PrintId, PrinterState, Range, RawBytes, Reported, serde_json};

use crate::support::{
    Fixture, HARNESS, OTHER_HARNESS, Watch, always, assessment, block_on, config, event,
    failure_alert, generated_assessment_schema, notification, port, schema_read_lock, skill_path,
    template_path, turn, unreadable,
};

/// The literal text of the committed template between its slots, in the order
/// the template writes them, and the slots in that same order.
fn segments(template: &str) -> (Vec<String>, Vec<&'static str>) {
    let mut positions: Vec<(usize, &'static str)> = SLOTS
        .iter()
        .map(|slot| {
            (
                template.find(slot).expect("the template declares the slot"),
                *slot,
            )
        })
        .collect();
    positions.sort_unstable();
    let mut literals = Vec::new();
    let mut order = Vec::new();
    let mut cursor = 0;
    for (at, slot) in positions {
        literals.push(template[cursor..at].to_owned());
        order.push(slot);
        cursor = at + slot.len();
    }
    literals.push(template[cursor..].to_owned());
    (literals, order)
}

/// What one prompt put in each slot, or `None` when it is not this template
/// with only its slots filled.
///
/// The first literal must be the prompt's own prefix and the last its own
/// suffix, so a port that put a sentence of its own before or after the
/// template fails here rather than being read as a longer filling.
fn fillings(literals: &[String], prompt: &str) -> Option<Vec<String>> {
    let first = literals.first()?;
    let last = literals.last()?;
    if !prompt.starts_with(first.as_str()) || !prompt.ends_with(last.as_str()) {
        return None;
    }
    let mut cursor = first.len();
    let end = prompt.len() - last.len();
    if end < cursor {
        return None;
    }
    let mut found = Vec::new();
    for literal in &literals[1..literals.len() - 1] {
        let at = cursor + prompt.get(cursor..end)?.find(literal.as_str())?;
        found.push(prompt.get(cursor..at)?.to_owned());
        cursor = at + literal.len();
    }
    found.push(prompt.get(cursor..end)?.to_owned());
    Some(found)
}

/// A situation in which everything is known, and an earlier event was never taken.
fn knowing_everything(print_id: PrintId) -> TurnSituation {
    TurnSituation {
        measured_finding: None,
        printer_state: Some(PrinterState::Paused),
        detector_warned: Some(false),
        detector_paused_the_print: Some(true),
        arrived_while_busy: vec![event(print_id, unreadable("an earlier alert"))],
        noticed: Some("print_ended: the print ended interrupted".to_owned()),
        frame_captured_at: None,
        image: Some("the whole camera frame, because no calibration is configured".to_owned()),
        image_kind: Some(printobserver_supervisor_api::ImageKind::WholeFrame),
        image_fallback: Some(printobserver_supervisor_api::ImageFallback {
            code: printobserver_supervisor_api::WholeFrameReasonCode::NoCalibration,
            message: "no camera calibration is configured".to_owned(),
        }),
    }
}

/// The prompt of the run request a turn was last built as, once that request
/// attaches exactly `image` and the prompt names no path of it — less the
/// engine's own instruction to answer to the schema, which a Claude Code run
/// carries after the template because it is held to the schema by its prompt.
fn attached_once(watch: &Watch, image: Option<&std::path::PathBuf>) -> String {
    let built = watch
        .requests()
        .last()
        .expect("the port built a run request")
        .clone();
    assert_eq!(
        built.images,
        image.into_iter().cloned().collect::<Vec<_>>(),
        "the turn's image is not the one image attached to its run"
    );
    let prompt = built
        .prompt
        .first()
        .expect("the run request carries a prompt")
        .clone();
    if let Some(path) = image {
        assert!(
            !prompt.contains(&path.display().to_string()),
            "the prompt names the image's path:\n{prompt}"
        );
    }
    assert_eq!(
        built.schema,
        Some(generated_assessment_schema()),
        "a Claude Code run was not handed the schema"
    );
    let schema = Schema::compile(
        &fs::read_to_string(generated_assessment_schema()).expect("the schema is readable"),
    )
    .expect("the schema compiles");
    assert!(
        !prompt.contains(&structured::prompt_instruction(schema.as_text())),
        "the prompt carries the engine's schema instruction:\n{prompt}"
    );
    prompt
}

/// Every prompt is the committed template with only its slots differing, the
/// actor it hands the agent is the agent in the session the turn ran in, and a
/// turn's image is attached to the run rather than named in its prompt.
#[test]
fn every_prompt_is_the_committed_template_with_only_its_slots_filled() {
    // Every answer here is judged by the checked-in schema, so it is held still.
    let schemas = schema_read_lock();
    let fixture = Fixture::new("prompting");
    let watch = Arc::new(Watch::default());
    let supervisor = port(
        config(
            &schemas,
            &fixture,
            HARNESS,
            &generated_assessment_schema(),
            always("SID-PROMPT", &assessment("the print is fine", "high")),
        ),
        &watch,
    );

    let template = fs::read_to_string(template_path()).expect("the committed template is readable");
    let (literals, order) = segments(&template);

    let picture = fixture.path("frame.jpg");
    // A JPEG by its leading bytes, which is all an attachment is held to here.
    fs::write(&picture, b"\xff\xd8\xff\xe0 not really a picture").expect("a scratch picture");
    let triggers = [
        (
            failure_alert(7, Some("bracket.gcode")),
            Some(picture.clone()),
        ),
        (notification("filament_change", 7, None), None),
        (unreadable("the body was not JSON"), Some(picture)),
    ];

    let mut seen = Vec::new();
    for (index, (payload, image)) in triggers.into_iter().enumerate() {
        let print_id = PrintId::new();
        let mut request = turn(print_id, event(print_id, payload), image.clone());
        // The first turn knew everything, and came after an event never taken.
        // It also arrived with the producer's own body, and its facts name an
        // image by digest and carry one reading in range and one outside it.
        if index == 0 {
            knowing_and_carrying_everything(&mut request, print_id);
        }
        let expected_event = event_as_shown(&request.event);
        let expected_situation = as_shown(&request.situation);
        let expected_facts = as_shown(&request.facts);
        let expected_command = request.context_command.clone();
        // A print's first turn runs in that print's first session.
        let expected_actor = actor_in(&format!("print-{print_id}"));
        let event_id = request.event.id;
        block_on(supervisor.run_turn(request, crate::support::access())).expect("the turn runs");

        let prompt = attached_once(&watch, image.as_ref());
        let found = fillings(&literals, &prompt).unwrap_or_else(|| {
            panic!("the prompt is not the committed template with only its slots filled:\n{prompt}")
        });
        for (slot, filling) in order.iter().zip(&found) {
            match *slot {
                EVENT_SLOT => assert_eq!(parsed(filling), expected_event),
                SITUATION_SLOT => assert_eq!(parsed(filling), expected_situation),
                FACTS_SLOT => assert_eq!(parsed(filling), expected_facts),
                CONTEXT_COMMAND_SLOT => assert_eq!(filling, &expected_command),
                ACTOR_SLOT => assert_eq!(filling, &expected_actor),
                // No turn here is handed a measured finding, so its section is
                // not written at all; and this port is configured with no
                // command a turn may run.
                MEASURED_SLOT | COMMANDS_SLOT => assert_eq!(filling, ""),
                other => panic!("the template declares an unknown slot {other}"),
            }
        }
        if index == 0 {
            shown_trimmed(&found, &order, print_id, event_id);
        }
        seen.push(found);
    }

    // The literals never moved: only the slots differ between the turns.
    assert_eq!(seen.len(), 3);
    let situation_at = order
        .iter()
        .position(|slot| *slot == SITUATION_SLOT)
        .expect("the template declares the situation");
    let known: serde_json::Value =
        serde_json::from_str(&seen[0][situation_at]).expect("the situation is JSON");
    assert_eq!(known["printer_state"], "paused");
    assert_eq!(known["detector_paused_the_print"], true);
    assert_eq!(
        known["arrived_while_busy"].as_array().map(Vec::len),
        Some(1)
    );
    let unknown: serde_json::Value =
        serde_json::from_str(&seen[1][situation_at]).expect("the situation is JSON");
    assert_eq!(
        unknown,
        serde_json::json!({
            "printer_state": null,
            "detector_warned": null,
            "detector_paused_the_print": null,
            "arrived_while_busy": [],
            "noticed": null,
        })
    );
    assert_ne!(
        seen[0], seen[1],
        "two different events filled the same slots"
    );
}

/// The actor document the agent names itself by in one session, spelled the
/// way the supervisor's own action requests read one. This crate cannot see
/// the core's type; the server's suite parses a real turn's actor as it.
fn actor_in(session_name: &str) -> String {
    serde_json::json!({ "agent": { "session_name": session_name } }).to_string()
}

/// The prompt one run request carries.
fn prompt_of(request: &oneharness_core::io::run::RunRequest) -> String {
    request
        .prompt
        .first()
        .expect("the run request carries a prompt")
        .clone()
}

/// A turn moved to a new session is prompted with the actor of the session it
/// moved to, not the one the harness refused: an agent naming a session the
/// turn no longer runs in is acting as somebody else.
#[test]
fn a_turn_moved_to_a_new_session_hands_the_agent_that_sessions_actor() {
    let schemas = schema_read_lock();
    let fixture = Fixture::new("prompting-moved");
    let schema = generated_assessment_schema();
    let print_id = PrintId::new();
    let answering = || always("SID-MOVED", &assessment("the print is fine", "high"));

    let first = port(
        config(&schemas, &fixture, HARNESS, &schema, answering()),
        &Arc::new(Watch::default()),
    );
    block_on(first.run_turn(
        turn(print_id, event(print_id, unreadable("first")), None),
        crate::support::access(),
    ))
    .expect("the first turn runs");
    drop(first);

    // The same state directory, and so the same session, on another identity,
    // which refuses to continue it: the turn moves to the print's second session.
    let watch = Arc::new(Watch::default());
    let moved = port(
        config(&schemas, &fixture, OTHER_HARNESS, &schema, answering()),
        &watch,
    );
    let after = block_on(moved.run_turn(
        turn(print_id, event(print_id, unreadable("second")), None),
        crate::support::access(),
    ))
    .expect("the moved turn runs");
    assert_eq!(after.session.session_name, format!("print-{print_id}-2"));

    let prompts: Vec<String> = watch.requests().iter().map(prompt_of).collect();
    let [refused, ran] = prompts.as_slice() else {
        panic!("the moved turn was not asked twice: {prompts:#?}");
    };
    let quoted = |session: &str| format!("--actor '{}'", actor_in(session));
    assert!(
        refused.contains(&quoted(&format!("print-{print_id}"))),
        "the refused attempt did not name the session it asked to continue:\n{refused}"
    );
    assert!(
        ran.contains(&quoted(&format!("print-{print_id}-2"))),
        "the turn that ran did not name the session it ran in:\n{ran}"
    );
    assert!(
        !ran.contains(&quoted(&format!("print-{print_id}"))),
        "the turn that ran still named the session the harness refused:\n{ran}"
    );
}

/// The committed template holds its slots and the framing saying what each
/// holds, and nothing procedural: how to act, which commands take the actor and
/// how to run them are the skill's, which every turn is sent as its system
/// prompt. Read off a real filled prompt, because that is what the agent reads.
#[test]
fn the_filled_prompt_holds_only_its_slots_and_their_framing() {
    let schemas = schema_read_lock();
    let fixture = Fixture::new("prompting-wording");
    let watch = Arc::new(Watch::default());
    let supervisor = port(
        config(
            &schemas,
            &fixture,
            HARNESS,
            &generated_assessment_schema(),
            always("SID-WORDING", &assessment("the print is fine", "high")),
        ),
        &watch,
    );
    let print_id = PrintId::new();
    block_on(supervisor.run_turn(
        turn(
            print_id,
            event(print_id, failure_alert(7, Some("bracket.gcode"))),
            None,
        ),
        crate::support::access(),
    ))
    .expect("the turn runs");
    let built = watch
        .requests()
        .first()
        .expect("the port built a run request")
        .clone();
    let prompt = prompt_of(&built);
    // The template wraps its prose at a fixed width, so it is read as words.
    let words = prompt.split_whitespace().collect::<Vec<_>>().join(" ");

    for heading in [
        "## The event",
        "## The situation when this turn began",
        "## The print's facts",
        "## The commands you may run",
        "The whole context:\nprintobserver context ",
        "Where a usage lists `--actor`:\n--actor '",
    ] {
        assert!(
            prompt.contains(heading),
            "the prompt frames no {heading:?}:\n{prompt}"
        );
    }
    for procedural in [
        "act as your skill describes",
        "Run this command and read what it answers",
        "Run every other command the same way",
        "Your skill says how to take a fresh look",
        "Once you have done what you decided to do",
        "## The picture",
    ] {
        assert!(
            !words.contains(procedural),
            "the prompt still carries the procedure {procedural:?}:\n{prompt}"
        );
    }
    let skill = built.system.expect("the run carries the skill");
    let skill_words = skill.split_whitespace().collect::<Vec<_>>().join(" ");
    for moved in [
        "Name no configuration.",
        "Give an actor only where a command's usage asks who.",
    ] {
        assert!(
            skill_words.contains(moved),
            "the skill does not say {moved:?}"
        );
    }
    assert!(
        prompt.contains(&format!(
            "--actor '{}'",
            actor_in(&format!("print-{print_id}"))
        )),
        "the prompt does not hand the agent its own actor:\n{prompt}"
    );
}

/// The committed skill's prose, split off its frontmatter by hand rather than
/// by the function under test: everything after the second line that is
/// exactly `---`.
fn committed_prose(committed: &str) -> &str {
    let rest = committed
        .strip_prefix("---\n")
        .expect("the committed skill opens with a frontmatter block");
    let closing = rest
        .find("\n---\n")
        .expect("the committed skill's frontmatter closes");
    &rest[closing + "\n---\n".len()..]
}

/// The skill's prose in the system text one port sends, built over the skill at
/// `skill`: everything before the two line breaks and the tool framing that
/// close it.
fn system_prompt_over(
    schemas: &crate::support::SchemaHold<crate::support::Shared>,
    fixture: &Fixture,
    skill: &std::path::Path,
) -> String {
    let schema = generated_assessment_schema();
    let environment = always("SID-SKILL", &assessment("the print is fine", "high"));
    let mut configured = config(schemas, fixture, HARNESS, &schema, environment);
    configured.skill_path = skill.to_path_buf();
    let watch = Arc::new(Watch::default());
    let supervisor = port(configured, &watch);
    let print_id = PrintId::new();
    block_on(supervisor.run_turn(
        turn(
            print_id,
            event(print_id, unreadable("the body was not JSON")),
            None,
        ),
        crate::support::access(),
    ))
    .expect("the turn runs");
    let sent = watch
        .requests()
        .last()
        .expect("the port built a run request")
        .system
        .clone()
        .expect("the request carries a system prompt");
    let skill = sent
        .strip_suffix(TOOL_FRAMING)
        .and_then(|rest| rest.strip_suffix("\n\n"))
        .unwrap_or_else(|| panic!("the system text does not end with the tool framing:\n{sent}"));
    skill.to_owned()
}

/// The system prompt is the prose of the skill file at the configured path,
/// read from the tree when the port is built.
#[test]
fn the_system_prompt_is_the_skill_file_at_the_configured_path() {
    // Every answer here is judged by the checked-in schema, so it is held still.
    let schemas = schema_read_lock();
    let fixture = Fixture::new("skill");

    // The committed skill, with its frontmatter removed: the skill's own text,
    // opening on its title and carrying none of the frontmatter's keys.
    let committed = fs::read_to_string(skill_path()).expect("the committed skill is readable");
    let prose = committed_prose(&committed);
    assert!(
        prose.starts_with("# Supervising a print\n"),
        "the committed skill's prose does not open on its title"
    );
    let sent = system_prompt_over(&schemas, &fixture, &skill_path());
    assert_eq!(
        sent, prose,
        "the system prompt is not the committed skill's prose"
    );
    assert!(
        !sent.contains("name: printobserver"),
        "the system prompt carries the skill's frontmatter"
    );

    // And a skill file whose content changes on disk changes what the request
    // carries, which a crate that embedded the skill's text could not do. A
    // file with no frontmatter is sent as it is.
    let scratch = fixture.path("skill.md");
    for (text, expected) in [
        (committed.as_str(), prose),
        (
            "Watch the print. Say what you see.",
            "Watch the print. Say what you see.",
        ),
    ] {
        fs::write(&scratch, text).expect("the scratch skill is writable");
        assert_eq!(
            system_prompt_over(&schemas, &fixture, &scratch),
            expected,
            "the system prompt did not follow the file at the configured path"
        );
    }
}

/// A skill as `gh skill install` rewrites it is sent as the same prose.
///
/// An install adds its own `metadata` to the frontmatter and reorders the keys
/// — a local install a `local-path`, a remote one where on the forge it came
/// from — and leaves the prose byte for byte. What a turn sends is the prose,
/// so neither shape changes it.
#[test]
fn a_skill_as_an_install_rewrote_it_is_sent_as_the_same_prose() {
    // Every answer here is judged by the checked-in schema, so it is held still.
    let schemas = schema_read_lock();
    let fixture = Fixture::new("skill-installed");
    let committed = fs::read_to_string(skill_path()).expect("the committed skill is readable");
    let prose = committed_prose(&committed);

    let installs = [
        (
            "local",
            "---\ndescription: Supervise one 3D print.\nlicense: MIT\nmetadata:\n    \
             local-path: /tmp/checkout/skills/printobserver\nname: printobserver\n---\n",
        ),
        (
            "remote",
            "---\ndescription: Supervise one 3D print.\nlicense: MIT\nmetadata:\n    \
             github-path: skills/printobserver\n    github-ref: main\n    \
             github-repo: nickderobertis/printobserver\n    \
             github-tree-sha: 0123456789abcdef0123456789abcdef01234567\n\
             name: printobserver\n---\n",
        ),
    ];
    for (install, frontmatter) in installs {
        let installed = fixture.path(&format!("{install}-SKILL.md"));
        fs::write(&installed, format!("{frontmatter}{prose}")).expect("an installed skill");
        assert_eq!(
            system_prompt_over(&schemas, &fixture, &installed),
            prose,
            "the {install} install's rewritten frontmatter changed the prose sent"
        );
    }
}

/// A skill whose frontmatter never closes is refused, naming the file, rather
/// than sent whole as the agent's instructions.
#[test]
fn a_skill_whose_frontmatter_never_closes_is_refused() {
    // The configuration every port here is built from reads the checked-in
    // assessment schema, so the schema tree is held still while it is read.
    let schemas = schema_read_lock();
    let fixture = Fixture::new("skill-unclosed");
    let unclosed = fixture.path("unclosed-SKILL.md");
    fs::write(
        &unclosed,
        "---\nname: printobserver\ndescription: Supervise one print.\n# Supervising\n",
    )
    .expect("an unclosed skill");
    let schema = generated_assessment_schema();
    let environment = always("SID-SKILL", &assessment("the print is fine", "high"));
    let mut configured = config(&schemas, &fixture, HARNESS, &schema, environment);
    configured.skill_path = unclosed;

    let refused = OneharnessSupervisor::open(configured)
        .expect_err("a port was built over a skill whose frontmatter never closes");
    assert!(
        matches!(refused, SupervisorError::Unavailable { .. }),
        "the refusal is not unavailability: {refused}"
    );
    let said = refused.to_string();
    assert!(
        said.contains("unclosed-SKILL.md") && said.contains("frontmatter"),
        "the refusal does not name the file and why: {said}"
    );
}

/// The split itself, over the shared cases `check-repo`'s own split is held to.
///
/// The adapter and `check-repo` each split a `SKILL.md` into frontmatter and
/// prose — one to send the prose, the other to measure it — and
/// `skill-prose-cases.json` beside this suite is the one set of inputs and
/// answers both are run over, so the two readings cannot drift apart unseen.
/// A `null` prose is a file refused as a frontmatter block that never closes.
#[test]
fn the_prose_is_everything_after_the_line_closing_the_frontmatter() {
    let cases: serde_json::Value = serde_json::from_str(include_str!("skill-prose-cases.json"))
        .expect("the shared cases are JSON");
    let cases = cases.as_array().expect("the shared cases are a list");
    assert!(!cases.is_empty(), "the shared cases carry no case");
    for case in cases {
        let named = case["case"].as_str().expect("every case is named");
        let text = case["text"].as_str().expect("every case carries a text");
        let expected = case["prose"].as_str().ok_or(UnclosedFrontmatter);
        assert_eq!(skill_prose(text), expected, "the case `{named}`");
    }
}

/// A turn is handed the usage line of each command it may run, as the program
/// prints them and in its order, and no line of any other command — however
/// alike its name begins.
#[test]
fn a_turn_is_handed_the_usage_of_the_commands_it_may_run_and_no_other() {
    let schemas = schema_read_lock();
    let fixture = Fixture::new("prompting-commands");
    let watch = Arc::new(Watch::default());
    let mut configured = config(
        &schemas,
        &fixture,
        HARNESS,
        &generated_assessment_schema(),
        always("SID-COMMANDS", &assessment("the print is fine", "high")),
    );
    configured.agent_commands = ["printobserver context", "printobserver set-fan-percent"]
        .map(|command| AgentCommand::new(command).expect("a command prefix"))
        .to_vec();
    configured.command_usage = [
        "printobserver server",
        "printobserver context --print-id <value> [--since <value>]",
        "printobserver contexts --print-id <value>",
        "printobserver register-spool --actor <json> --name <value> --reason <value>",
        "printobserver set-fan-percent --print-id <value> --actor <json> --percent <value> --reason <value>",
    ]
    .map(str::to_owned)
    .to_vec();
    let supervisor = port(configured, &watch);
    let print_id = PrintId::new();
    block_on(supervisor.run_turn(
        turn(print_id, event(print_id, failure_alert(7, None)), None),
        crate::support::access(),
    ))
    .expect("the turn runs");
    let prompt = attached_once(&watch, None);
    let template = fs::read_to_string(template_path()).expect("the committed template is readable");
    let (literals, order) = segments(&template);
    let found = fillings(&literals, &prompt).expect("the prompt is the template filled");
    let at = order
        .iter()
        .position(|slot| *slot == COMMANDS_SLOT)
        .expect("the template declares the commands");
    assert_eq!(
        found[at],
        "printobserver context --print-id <value> [--since <value>]\n\
         printobserver set-fan-percent --print-id <value> --actor <json> --percent <value> --reason <value>"
    );
}

/// Hold the first turn's slots to what it was handed less what no turn reads:
/// its facts without the image's digest and with the reading in range as its
/// value, and its event without the producer's own body.
fn shown_trimmed(found: &[String], order: &[&str], print_id: PrintId, event_id: EventId) {
    let at = |wanted: &str| {
        order
            .iter()
            .position(|slot| *slot == wanted)
            .unwrap_or_else(|| panic!("the template declares no {wanted}"))
    };
    assert_eq!(
        parsed(&found[at(FACTS_SLOT)]),
        serde_json::json!({
            "print": { "id": print_id, "state": "printing" },
            "slicer": { "layer": 12, "z_mm": 2.4, "types": ["Perimeter"] },
            "latest_image": { "id": "frame-1" },
            "bed": {
                "actual_c": 60.0,
                "target_c": Reported::new(300.0, Range::new(0.0, 120.0)),
            },
        }),
        "the facts are shown without the digest, and the reading in range as its value"
    );
    let shown_event = parsed(&found[at(EVENT_SLOT)]);
    assert_eq!(shown_event["id"], serde_json::json!(event_id));
    for unshown in ["raw", "print_id", "received_at", "image"] {
        assert!(
            shown_event.get(unshown).is_none(),
            "the event is shown with its `{unshown}`: {shown_event}"
        );
    }
    for unshown in ["printer", "job"] {
        assert!(
            shown_event["payload"].get(unshown).is_none(),
            "the event's payload is shown with its `{unshown}`, which the facts state: {shown_event}"
        );
    }
    assert!(
        shown_event["payload"].get("is_warning").is_some(),
        "the event's own payload was lost: {shown_event}"
    );
}

/// The triggering event as a turn's prompt shows it: [`as_shown`], less the
/// print, its arrival and its image, and its payload's printer and job, which
/// the facts carry.
fn event_as_shown(event: &printobserver_types::EventRecord) -> serde_json::Value {
    let mut shown = as_shown(event);
    if let Some(fields) = shown.as_object_mut() {
        for unshown in ["print_id", "received_at", "image"] {
            fields.remove(unshown);
        }
        if let Some(payload) = fields.get_mut("payload").and_then(|p| p.as_object_mut()) {
            payload.remove("printer");
            payload.remove("job");
        }
    }
    shown
}

/// The first turn of the template test: it knew everything, came after an
/// event never taken, arrived with the producer's own body, an image and the
/// printer and job the facts state too, and its facts name an image by digest
/// and carry one reading in range and one outside it.
fn knowing_and_carrying_everything(request: &mut TurnRequest, print_id: PrintId) {
    request.situation = knowing_everything(print_id);
    request.event.raw = Some(RawBytes::new(b"{\"as\":\"posted\"}".to_vec()));
    // It names the image it arrived with, and the printer and job the
    // facts state too.
    request.event.image = Some(printobserver_types::ImageRef {
        id: printobserver_types::ImageId::new(),
        sha256: "cd34".to_owned(),
    });
    let payload = request
        .event
        .body
        .payload
        .as_object_mut()
        .expect("an object");
    payload.insert(
        "printer".to_owned(),
        serde_json::json!({ "bed": { "actual_c": 60.0 } }),
    );
    payload.insert("job".to_owned(), serde_json::json!({ "completion": 0.5 }));
    request.facts = serde_json::json!({
        "print": { "id": print_id, "state": "printing" },
        "slicer": { "layer": 12, "z_mm": 2.4, "types": ["Perimeter"] },
        "latest_image": { "id": "frame-1", "sha256": "ab12" },
        "bed": {
            "actual_c": Reported::new(60.0, Range::new(0.0, 120.0)),
            "target_c": Reported::new(300.0, Range::new(0.0, 120.0)),
        },
    })
    .as_object()
    .cloned();
}

/// One JSON slot of a prompt, which is compact: written on one line.
fn parsed(filling: &str) -> serde_json::Value {
    assert!(
        !filling.contains('\n'),
        "a JSON slot spans lines:\n{filling}"
    );
    serde_json::from_str(filling).expect("a JSON slot is JSON")
}

/// `value` as a turn's prompt shows it: no event's `raw` body, no image's
/// content digest at any depth, and a reading inside its range as its value.
fn as_shown<T: serde::Serialize>(value: &T) -> serde_json::Value {
    fn trim(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(fields) => {
                fields.remove("sha256");
                for field in fields.values_mut() {
                    trim(field);
                    if let Ok(reading) = serde_json::from_value::<Reported<f64>>(field.clone())
                        && !reading.out_of_range()
                    {
                        *field = serde_json::Value::from(reading.value());
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter_mut().for_each(trim),
            _ => {}
        }
    }
    let mut shown = serde_json::to_value(value).expect("it is writable");
    if let Some(fields) = shown.as_object_mut() {
        fields.remove("raw");
    }
    trim(&mut shown);
    shown
}
