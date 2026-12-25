//! The closed surface: which commands exist, and what each one accepts.
//!
//! Nothing here is compared against a list this crate keeps. The command set is
//! compared against the contracts' own `PrintAction` and `SpoolCommand` and the
//! reads the server declares beside them; each command's accepted options are
//! compared against the fields that variant declares, or against
//! the request schema the server declares for that route; and the global
//! options are compared against the four this program's own task fixes and
//! spells out below. So growing a declaration in this crate cannot satisfy any
//! of it.
//!
//! # The bound is both ways
//!
//! An **upper** bound alone would be satisfied by a command that accepted no
//! target temperature and always sent one fixed number: a closed command set, a
//! closed schema, every rejection check passed, and the wrong request made. So
//! every field the derivation names as required is also asserted to be
//! **accepted**, and the fixture for that is a command whose declared payload
//! field is absent from its parser while the rest of its schema is intact —
//! which is the shape a fixed internal value hides behind.
//!
//! # Every assertion here is driven over a violation as well as over the tree
//!
//! A check that has never refused anything is a check nobody has proven refuses
//! anything, so each rule is driven over a surface carrying exactly the defect
//! it is about.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command as Process;

use printobserver::surface::{
    CREDENTIAL_ISSUE_COMMAND, CREDENTIAL_VERIFIER_COMMAND, Field, Form, GLOBAL_OPTIONS,
    LOCAL_COMMANDS, SERVE_COMMAND, SIGN_IN_COMMAND, Supply, WATCH_COMMAND, command_for, option_for,
    surface,
};
use printobserver_server::operations::{ActionKind, PrintAction, RecoveryAction, SpoolCommand};
use printobserver_server::{
    BESIDE_THE_ACTIONS, Located, OPERATIONS, Parameter, RECOVERY_STATUS, ValueKind,
};
use printobserver_types::serde_json::Value;

/// The operations this program has beside the vocabularies, as its own tasks
/// name them, every one a read but three writes: the prints listing, status, context, the image read and
/// materialization, history, the event log after a cursor, a fresh look at a
/// print and one at the printer, the manifest's read and write, the spool
/// ledger's four reads — the spools, one spool, the printer's own history and
/// a filament check — the three writes beside the manifest's, the operator's
/// word that the bed is clear, a recheck of a print's camera and a check of the
/// camera on the empty sheet before a print, a check of the supervising
/// agent's harness, and a check that the failure detector's record is read.
///
/// Written out here rather than read from the server, and then held against
/// what the server declares — so a server that grew another read would fail
/// this rather than quietly grow this program's surface.
const BESIDE_THE_VOCABULARIES: [&str; 22] = [
    "prints",
    "status",
    "context",
    "image",
    "history",
    "events",
    "look",
    "printer_look",
    "manifest_get",
    "manifest_set",
    "spools",
    "spool",
    "printer_history",
    "preflight",
    "bed_clear",
    "hold_setting",
    "report_fans",
    "recheck_camera",
    "check_camera",
    "check_harness",
    "check_detector",
    "check_resume",
];

/// Every option `watch` takes of its own, as its task fixes them: the print
/// and the cursor its read names, a kind to pass and a kind never to pass, the
/// sampling, the heartbeat and how long to retry an unreachable server.
const WATCH_OPTIONS: [&str; 7] = [
    "--print-id",
    "--after",
    "--kind",
    "--exclude-kind",
    "--sample",
    "--heartbeat-s",
    "--reconnect-s",
];

/// The four options every command takes beside its own values, as this
/// program's own task fixes them. Nothing may be added without amending that
/// task.
const GLOBALS: [&str; 4] = ["--json", "--config", "--help", "--version"];

/// Every spelling of an address or a credential a surface must never accept.
const NEVER_ACCEPTED: [&str; 10] = [
    "server",
    "address",
    "url",
    "host",
    "credential",
    "token",
    "secret",
    "password",
    "api-key",
    "auth",
];

/// The contracts' own action vocabulary, as its schema declares it.
fn action_schema() -> Value {
    printobserver_types::schemars::schema_for!(PrintAction).to_value()
}

/// One variant of that vocabulary, found by the tag it is spelled with.
fn variant(tag: &str) -> Value {
    action_schema()
        .get("oneOf")
        .and_then(Value::as_array)
        .expect("the action vocabulary is a closed set of variants")
        .iter()
        .find(|variant| {
            variant
                .pointer("/properties/action/const")
                .and_then(Value::as_str)
                == Some(tag)
        })
        .unwrap_or_else(|| panic!("the contracts declare no action tagged `{tag}`"))
        .clone()
}

/// The contracts' own spool vocabulary, as its schema declares it.
fn command_schema() -> Value {
    printobserver_types::schemars::schema_for!(SpoolCommand).to_value()
}

/// Every tag the contracts' own spool vocabulary declares.
fn command_tags() -> BTreeSet<String> {
    command_schema()
        .get("oneOf")
        .and_then(Value::as_array)
        .expect("the spool vocabulary is a closed set of variants")
        .iter()
        .map(|variant| {
            variant
                .pointer("/properties/command/const")
                .and_then(Value::as_str)
                .expect("every variant is tagged with the command it is")
                .to_owned()
        })
        .collect()
}

/// The fields one spool command declares, and which it declares as required,
/// less its tag.
fn command_fields(tag: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let declared = command_schema()
        .get("oneOf")
        .and_then(Value::as_array)
        .and_then(|variants| {
            variants
                .iter()
                .find(|variant| {
                    variant
                        .pointer("/properties/command/const")
                        .and_then(Value::as_str)
                        == Some(tag)
                })
                .cloned()
        })
        .unwrap_or_else(|| panic!("the contracts declare no spool command tagged `{tag}`"));
    let all = declared
        .get("properties")
        .and_then(Value::as_object)
        .expect("a variant declares its fields")
        .keys()
        .filter(|name| name.as_str() != "command")
        .cloned()
        .collect();
    let required = declared
        .get("required")
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| *name != "command")
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    (all, required)
}

/// The contracts' own recovery vocabulary, as its schema declares it.
fn recovery_schema() -> Value {
    printobserver_types::schemars::schema_for!(RecoveryAction).to_value()
}

/// Every tag the contracts' own recovery vocabulary declares.
fn recovery_tags() -> BTreeSet<String> {
    recovery_schema()
        .get("oneOf")
        .and_then(Value::as_array)
        .expect("the recovery vocabulary is a closed set of variants")
        .iter()
        .map(|variant| {
            variant
                .pointer("/properties/action/const")
                .and_then(Value::as_str)
                .expect("every variant is tagged with the action it is")
                .to_owned()
        })
        .collect()
}

/// The fields one recovery action declares, and which it declares as
/// required, less its tag — and the actor and the reason every recovery
/// request carries beside them, both required.
fn recovery_fields(tag: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let declared = recovery_schema()
        .get("oneOf")
        .and_then(Value::as_array)
        .and_then(|variants| {
            variants
                .iter()
                .find(|variant| {
                    variant
                        .pointer("/properties/action/const")
                        .and_then(Value::as_str)
                        == Some(tag)
                })
                .cloned()
        })
        .unwrap_or_else(|| panic!("the contracts declare no recovery action tagged `{tag}`"));
    let beside = ["actor".to_owned(), "reason".to_owned()];
    let mut all: BTreeSet<String> = declared
        .get("properties")
        .and_then(Value::as_object)
        .expect("a variant declares its fields")
        .keys()
        .filter(|name| name.as_str() != "action")
        .cloned()
        .collect();
    all.extend(beside.clone());
    let mut required: BTreeSet<String> = declared
        .get("required")
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| *name != "action")
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    required.extend(beside);
    (all, required)
}

/// Every tag the contracts' own action vocabulary declares.
fn action_tags() -> BTreeSet<String> {
    action_schema()
        .get("oneOf")
        .and_then(Value::as_array)
        .expect("the action vocabulary is a closed set of variants")
        .iter()
        .map(|variant| {
            variant
                .pointer("/properties/action/const")
                .and_then(Value::as_str)
                .expect("every variant is tagged with the action it is")
                .to_owned()
        })
        .collect()
}

/// The fields one variant declares, and which of them it declares as required.
///
/// The tag itself is not one: a caller never supplies it, because the command
/// they typed is what names the action.
fn variant_fields(tag: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let declared = variant(tag);
    let all = declared
        .get("properties")
        .and_then(Value::as_object)
        .expect("a variant declares its fields")
        .keys()
        .filter(|name| name.as_str() != "action")
        .cloned()
        .collect();
    let required = declared
        .get("required")
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| *name != "action")
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    (all, required)
}

/// The values one route takes outside its body: its path's own segments, and
/// whatever it declares after the question mark.
fn outside_the_body(name: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let operation = printobserver_server::operation(name).expect("the server serves this");
    let mut all = BTreeSet::new();
    let mut required = BTreeSet::new();
    for segment in operation.path.split('/') {
        if let Some(held) = segment
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        {
            all.insert(held.to_owned());
            required.insert(held.to_owned());
        }
    }
    for declared in operation.query {
        all.insert(declared.name.to_owned());
        if declared.required {
            required.insert(declared.name.to_owned());
        }
    }
    (all, required)
}

/// Every value one client command may take, and every value it must take.
///
/// For a command carrying an action of the vocabulary, the body is what that
/// variant declares — read from the contracts rather than from anything this
/// crate or the server writes down. For a read it is the request schema the
/// server declares for that route. Both are joined with the values the route
/// takes outside its body, because a route with a hole in its path is not a
/// route.
fn derived(name: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let operation = printobserver_server::operation(name).expect("the server serves this");
    let (mut all, mut required) = outside_the_body(name);
    let tag_of = |kind: ActionKind| {
        printobserver_types::serde_json::to_value(kind)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .expect("an action renders as the tag it is spelled by")
    };
    match (
        operation.action_kind(),
        operation.command_kind(),
        operation.recovery_kind(),
    ) {
        (Some(kind), _, _) => {
            let (fields, needed) = variant_fields(&tag_of(kind));
            all.extend(fields);
            required.extend(needed);
        }
        (None, Some(kind), _) => {
            let (fields, needed) = command_fields(&tag_of(kind));
            all.extend(fields);
            required.extend(needed);
        }
        (None, None, Some(kind)) => {
            let (fields, needed) = recovery_fields(kind.as_str());
            all.extend(fields);
            required.extend(needed);
        }
        (None, None, None) => {
            for parameter in operation.request() {
                if parameter.located != Located::Body {
                    continue;
                }
                all.insert(parameter.name.clone());
                if parameter.required {
                    required.insert(parameter.name);
                }
            }
        }
    }
    (all, required)
}

/// Every command a surface is required to have: one per action, spool command
/// and recovery action of the contracts, the recovery read, one per read this
/// program's own tasks name, the four that are not requests, and `watch`.
fn wanted_commands() -> BTreeSet<String> {
    let mut wanted: BTreeSet<String> = action_tags().iter().map(|tag| command_for(tag)).collect();
    wanted.extend(command_tags().iter().map(|tag| command_for(tag)));
    wanted.extend(recovery_tags().iter().map(|tag| command_for(tag)));
    wanted.insert(command_for(RECOVERY_STATUS));
    // A read the server declares as another's printer-wide form is reached
    // through that one's command, and has none of its own.
    wanted.extend(
        BESIDE_THE_VOCABULARIES
            .iter()
            .filter(|read| printobserver_server::printer_wide_of(read).is_none())
            .map(|read| command_for(read)),
    );
    wanted.insert("server".to_owned());
    wanted.insert("sign-in".to_owned());
    wanted.insert("credential issue".to_owned());
    wanted.insert("credential verifier".to_owned());
    wanted.insert(WATCH_COMMAND.to_owned());
    wanted
}

/// Every finding against one surface, over the closed-surface rule entire.
///
/// The globals are a parameter rather than a constant read here, so that a
/// surface carrying a fifth one can be driven through this and refused.
fn findings(surface: &[printobserver::surface::Command], globals: &[&str]) -> Vec<String> {
    let mut found = Vec::new();

    let wanted = wanted_commands();
    let present: BTreeSet<String> = surface.iter().map(|command| command.name.clone()).collect();
    found.extend(
        wanted
            .difference(&present)
            .map(|missing| format!("`{missing}` is an operation this program does not have")),
    );
    found.extend(
        present
            .difference(&wanted)
            .map(|extra| format!("`{extra}` is a command naming no operation this program has")),
    );

    for spelled in globals {
        if !GLOBALS.contains(spelled) {
            found.push(format!(
                "`{spelled}` is a global option outside the four this program's own task fixes"
            ));
        }
    }

    for command in surface {
        let taken: BTreeSet<String> = command.options().into_iter().collect();
        for option in &taken {
            if NEVER_ACCEPTED
                .iter()
                .any(|forbidden| option.contains(forbidden))
            {
                found.push(format!(
                    "`{}` accepts `{option}`, and where a server is and what authenticates \
                     to it are never an argument or an option",
                    command.name
                ));
            }
            if globals.contains(&option.as_str()) {
                found.push(format!(
                    "`{}` accepts `{option}` as one of its own values, and it is a global",
                    command.name
                ));
            }
        }
        if LOCAL_COMMANDS.contains(&command.name.as_str()) {
            // One flag, and only on `credential issue`: the one that lets it
            // replace an operator configuration already there.
            let flagged: BTreeSet<String> = if command.name == "credential issue" {
                BTreeSet::from(["--replace".to_owned()])
            } else {
                BTreeSet::new()
            };
            found.extend(taken.difference(&flagged).map(|option| {
                format!(
                    "`{}` accepts `{option}`, and it takes no value of its own",
                    command.name
                )
            }));
            continue;
        }
        if command.name == WATCH_COMMAND {
            found.extend(watch_findings(&taken));
            continue;
        }
        let Some(operation) = command.operation.as_ref() else {
            found.push(format!("`{}` names no operation", command.name));
            continue;
        };
        let (all, required) = derived(operation.name);
        let admitted: BTreeSet<String> = all
            .iter()
            .flat_map(|name| {
                let spelled = option_for(name);
                [format!("{spelled}-file"), spelled]
            })
            .collect();
        found.extend(taken.difference(&admitted).map(|extra| {
            format!(
                "`{}` accepts `{extra}`, which nothing outside this crate names",
                command.name
            )
        }));
        let carried: BTreeSet<String> = command
            .fields
            .iter()
            .map(|field| field.parameter.name.clone())
            .collect();
        found.extend(required.difference(&carried).map(|missing| {
            format!(
                "`{}` accepts no form of `{missing}`, which the declaration names as \
                 required — so this program supplies it rather than the caller",
                command.name
            )
        }));
    }
    found
}

/// What `watch` takes that its task does not fix, or lacks of what it does.
fn watch_findings(taken: &BTreeSet<String>) -> Vec<String> {
    let fixed: BTreeSet<String> = WATCH_OPTIONS.iter().map(|one| (*one).to_owned()).collect();
    taken
        .symmetric_difference(&fixed)
        .map(|option| {
            format!("`{WATCH_COMMAND}` takes `{option}` or lacks it, and its own options are fixed")
        })
        .collect()
}

/// The surface this program ships satisfies its own closed-surface rule.
#[test]
fn the_surface_this_program_ships_is_the_one_the_contracts_and_the_server_declare() {
    let found = findings(&surface(), &GLOBAL_OPTIONS);

    assert!(
        found.is_empty(),
        "the shipped surface is refused: {found:#?}"
    );
}

/// The server declares exactly the reads this program's own tasks name.
#[test]
fn the_server_declares_exactly_the_reads_this_task_names() {
    assert_eq!(
        BESIDE_THE_ACTIONS.iter().copied().collect::<BTreeSet<_>>(),
        BESIDE_THE_VOCABULARIES
            .iter()
            .copied()
            .collect::<BTreeSet<_>>(),
        "the reads the server serves beside the action vocabulary are not the reads this \
         program's own task names"
    );
    assert_eq!(
        OPERATIONS.len(),
        action_tags().len()
            + command_tags().len()
            + recovery_tags().len()
            + 1
            + BESIDE_THE_VOCABULARIES.len(),
        "the server serves an operation that is neither an action of the vocabulary nor one \
         of the reads this program's own task names"
    );
}

/// The global options are exactly the four the task fixes.
#[test]
fn the_global_options_are_the_four_the_task_fixes() {
    assert_eq!(GLOBAL_OPTIONS, GLOBALS);
}

/// One command missing from a surface is refused naming it.
#[test]
fn an_operation_with_no_command_is_refused() {
    let mut broken = surface();
    broken.retain(|command| command.name != "pause");

    let found = findings(&broken, &GLOBAL_OPTIONS);

    assert!(
        found.iter().any(|finding| finding.contains("`pause`")),
        "a surface that lost the command for an action of the vocabulary was accepted: \
         {found:#?}"
    );
}

/// A printer-wide form given a command of its own is refused naming it: it is
/// reached through its print's command, which takes the print as optional.
#[test]
fn a_printer_wide_form_with_a_command_of_its_own_is_refused() {
    let mut broken = surface();
    let mut separate = broken
        .iter()
        .find(|command| command.name == "look")
        .expect("the look is a command")
        .clone();
    separate.name = command_for("printer_look");
    broken.push(separate);

    let found = findings(&broken, &GLOBAL_OPTIONS);

    assert!(
        found
            .iter()
            .any(|finding| finding.contains("`printer-look`")),
        "a printer-wide form with a command of its own was accepted: {found:#?}"
    );
}

/// The look takes its print as optional, because a look naming none is the
/// printer's, and so does a start, because a start naming none is made under a
/// print this program mints; every other command naming a print requires it.
#[test]
fn only_a_command_with_a_printer_wide_form_or_a_minted_print_takes_its_print_as_optional() {
    for command in surface() {
        let Some(operation) = command.operation else {
            continue;
        };
        let Some(print) = command
            .fields
            .iter()
            .find(|field| field.parameter.name == "print_id")
        else {
            continue;
        };
        if operation.path.contains("{print_id}") {
            assert_eq!(
                print.required(),
                operation.printer_wide.is_none() && !operation.mints_print,
                "`{}` takes its print as {}",
                command.name,
                if print.required() {
                    "required"
                } else {
                    "optional"
                }
            );
        }
    }
}

/// One command naming no operation is refused naming it.
#[test]
fn a_command_naming_no_operation_is_refused() {
    let mut broken = surface();
    let mut invented = broken[1].clone();
    invented.name = "reboot".to_owned();
    broken.push(invented);

    let found = findings(&broken, &GLOBAL_OPTIONS);

    assert!(
        found.iter().any(|finding| finding.contains("`reboot`")),
        "a command naming no operation was accepted: {found:#?}"
    );
}

/// One field of one command, invented for a fixture.
fn invented_field(name: &str, kind: ValueKind, required: bool) -> Field {
    Field {
        parameter: Parameter {
            name: name.to_owned(),
            required,
            located: Located::Body,
            kind,
            repeated: false,
        },
        forms: vec![Form {
            option: option_for(name),
            supply: Supply::Value,
        }],
    }
}

/// One command of a surface, doctored by a fixture.
fn doctored(
    name: &str,
    change: impl Fn(&mut printobserver::surface::Command),
) -> Vec<printobserver::surface::Command> {
    let mut broken = surface();
    let found = broken
        .iter_mut()
        .find(|command| command.name == name)
        .unwrap_or_else(|| panic!("this program has a `{name}` command"));
    change(found);
    broken
}

/// An option nothing outside this crate names is refused.
///
/// The fixture is an unrelated option — neither an address nor a credential —
/// which a declaration beside the parser would have admitted. That is the whole
/// point: the comparison is against another crate's closed type, so growing
/// anything here cannot buy it back.
#[test]
fn an_option_nothing_outside_this_crate_names_is_refused() {
    let broken = doctored("pause", |command| {
        command
            .fields
            .push(invented_field("fast", ValueKind::Boolean, false));
    });

    let found = findings(&broken, &GLOBAL_OPTIONS);

    assert!(
        found
            .iter()
            .any(|finding| finding.contains("--fast") && finding.contains("nothing outside")),
        "a command accepting an option nothing declares was accepted: {found:#?}"
    );
}

/// A global option outside the fixed four is refused.
#[test]
fn a_global_option_outside_the_fixed_four_is_refused() {
    let found = findings(
        &surface(),
        &["--json", "--config", "--help", "--version", "--verbose"],
    );

    assert!(
        found.iter().any(|finding| finding.contains("--verbose")),
        "a fifth global option was accepted: {found:#?}"
    );
}

/// A command accepting a server address or a credential is refused.
#[test]
fn a_command_accepting_an_address_or_a_credential_is_refused() {
    for (spelled, kind) in [("server", ValueKind::Text), ("credential", ValueKind::Text)] {
        let broken = doctored("status", |command| {
            command.fields.push(invented_field(spelled, kind, false));
        });

        let found = findings(&broken, &GLOBAL_OPTIONS);

        assert!(
            found
                .iter()
                .any(|finding| finding.contains(&option_for(spelled))),
            "a command accepting `{spelled}` was accepted: {found:#?}"
        );
    }
}

/// A command that accepts no form of a required field is refused.
///
/// This is the lower bound, and the fixture is the shape a fixed internal value
/// hides behind: the rest of the command's schema is intact and the one
/// declared payload field is simply not there, so the caller cannot supply it
/// and the program supplies it for them.
#[test]
fn a_command_that_accepts_no_form_of_a_required_field_is_refused() {
    for (command, field) in [
        ("set-bed-target-c", "target_c"),
        ("start-print", "manifest"),
        ("pause", "reason"),
        ("acknowledge-failure", "disposition"),
    ] {
        let broken = doctored(command, |found| {
            found.fields.retain(|held| held.parameter.name != field);
        });

        let found = findings(&broken, &GLOBAL_OPTIONS);

        assert!(
            found
                .iter()
                .any(|finding| finding.contains(field) && finding.contains("required")),
            "`{command}` with no way to supply `{field}` was accepted: {found:#?}"
        );
    }
}

/// One invocation of the built program, and everything it said.
fn run(arguments: &[&str]) -> (Option<i32>, String) {
    let output = Process::new(env!("CARGO_BIN_EXE_printobserver"))
        .args(arguments)
        // No configuration anywhere, so nothing here reaches a server: what is
        // being read is what the parser makes of the arguments.
        .env_remove("PRINTOBSERVER_SERVER")
        .env_remove("PRINTOBSERVER_CREDENTIAL")
        .output()
        .expect("the built `printobserver` binary should be spawnable");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned()
            + &String::from_utf8_lossy(&output.stderr),
    )
}

/// The parser accepts exactly the options the surface declares.
///
/// Both directions, driven over the real program: every declared option is one
/// the parser knows, and an option no command declares is refused naming it. So
/// the surface the tests above rule on is the surface the program actually has
/// rather than a description of it.
#[test]
fn the_parser_accepts_exactly_the_options_the_surface_declares() {
    let mut spellings: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for command in surface() {
        spellings.insert(command.name.clone(), command.options());
    }
    for (name, options) in spellings {
        let words: Vec<&str> = name.split_whitespace().collect();
        for option in &options {
            let (_, said) = run(&[words.as_slice(), &[option.as_str(), "1"]].concat());
            assert!(
                !said.contains(&format!("`{option}` is not an option")),
                "`{name}` declares `{option}` and its parser refuses it: {said}"
            );
        }
        let (code, said) = run(&[words.as_slice(), &["--fast", "1"]].concat());
        assert_eq!(code, Some(2), "`{name} --fast` was not refused: {said}");
        assert!(
            said.contains("`--fast` is not an option"),
            "`{name} --fast` was refused without naming it: {said}"
        );
    }
}

/// Every command of the surface names an operation, except the one that runs
/// the server, the one that signs its harness in, the two that issue and
/// verify the operator's credential, and the one that composes the events read
/// into a stream.
#[test]
fn only_the_commands_that_run_the_server_sign_it_in_and_handle_credentials_name_no_operation() {
    let without: Vec<String> = surface()
        .into_iter()
        .filter(|command| !command.is_client())
        .map(|command| command.name)
        .collect();

    assert_eq!(
        without,
        vec![
            SERVE_COMMAND.to_owned(),
            SIGN_IN_COMMAND.to_owned(),
            CREDENTIAL_ISSUE_COMMAND.to_owned(),
            CREDENTIAL_VERIFIER_COMMAND.to_owned(),
            WATCH_COMMAND.to_owned(),
        ]
    );
}

/// A command that is not a request to a running server, beside the four that
/// are declared, is refused.
#[test]
fn a_third_command_naming_no_operation_is_refused() {
    let mut broken = surface();
    broken.push(printobserver::surface::Command {
        name: "reset".to_owned(),
        operation: None,
        fields: Vec::new(),
        flags: Vec::new(),
    });

    let found = findings(&broken, &GLOBAL_OPTIONS);

    assert!(
        found.iter().any(|finding| finding.contains("`reset`")),
        "a command naming no operation beside the local ones was accepted: {found:#?}"
    );
}

/// Every action of the vocabulary is one this program has a command for.
#[test]
fn every_action_of_the_vocabulary_has_a_command() {
    let named: BTreeSet<String> = surface()
        .into_iter()
        .filter_map(|command| command.operation)
        .filter_map(|operation| operation.action_kind())
        .map(|kind| format!("{kind:?}"))
        .collect();
    let declared: BTreeSet<String> = [
        ActionKind::Pause,
        ActionKind::Resume,
        ActionKind::Cancel,
        ActionKind::StartPrint,
        ActionKind::SetFeedrateFactor,
        ActionKind::SetFlowrateFactor,
        ActionKind::SetToolTargetC,
        ActionKind::SetBedTargetC,
        ActionKind::SetFanPercent,
        ActionKind::RestoreChamber,
        ActionKind::SetChamberFan,
        ActionKind::AcknowledgeFailure,
        ActionKind::ClosePrint,
    ]
    .into_iter()
    .map(|kind| format!("{kind:?}"))
    .collect();

    assert_eq!(named, declared);
}
